//! Optional Codex desktop adapter. Only the daemon owns the live connection.
//! Protocol attribution and license: see NOTICE.md in this directory.
pub(crate) mod actions;
mod launch;
pub use launch::{
    available, catalog_home, catalog_runtime, integration_enabled, launch_status,
    queue_send_available, queue_sendable, resolve_launch, select_target, LaunchStatus,
    UnavailableReason,
};
pub(crate) mod models;
pub use models::list_models;
pub use models::validate_task_speed;
pub mod protocol;
pub mod requests;
mod runtime;
pub(crate) use runtime::session_model;
pub use runtime::CreateTransport;

use crate::agents::model_catalog::ModelChoice;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{atomic::Ordering, Arc, Mutex, OnceLock},
    time::Duration,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub app_path: String,
    pub codex_home: String,
    pub launch_preference: LaunchTarget,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchTarget {
    Terminal,
    #[default]
    Desktop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexSkillInput {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Operation {
    Status,
    Open {
        session_id: Option<String>,
    },
    Send {
        session_id: String,
        text: String,
        files: Vec<String>,
        id: String,
    },
    Stop {
        session_id: String,
        id: String,
    },
    Create {
        cwd: String,
        text: String,
        files: Vec<String>,
        permission: String,
        id: String,
        /// The model to start the thread with; absent leaves it to Codex's configuration.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The reasoning effort to start the thread with; absent likewise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed: Option<crate::agents::model_catalog::TaskSpeed>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<CodexSkillInput>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_title: Option<String>,
    pub cwd: String,
}
#[derive(Clone, Default)]
pub struct Session {
    pub meta: Option<SessionMeta>,
    pub owner: Option<String>,
    pub state: Arc<Value>,
    pub revision: Option<u64>,
    pub connected: bool,
    pub error: Option<String>,
}
impl Session {
    fn sync_native_title(&mut self) {
        if !self.connected {
            return;
        }
        if let Some(title) = self.state["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            if let Some(meta) = &mut self.meta {
                meta.title = title.to_string();
            }
        }
    }

    pub fn active(&self) -> bool {
        self.connected && self.state["threadRuntimeStatus"]["type"] == "active"
    }
    pub fn latest_text(&self) -> Option<String> {
        for turn in protocol::turns(&self.state).into_iter().rev() {
            for item in protocol::entities(&turn["items"]).into_iter().rev() {
                if matches!(
                    item["type"].as_str(),
                    Some("agentMessage" | "assistantMessage")
                ) {
                    if let Some(text) = item["text"].as_str().filter(|s| !s.is_empty()) {
                        let text = crate::agents::codex_heartbeat::display_text(text);
                        return Some(
                            text.chars()
                                .rev()
                                .take(12000)
                                .collect::<String>()
                                .chars()
                                .rev()
                                .collect(),
                        );
                    }
                }
            }
        }
        None
    }

    pub fn latest_observation_text(&self) -> Option<crate::agents::observation::LatestText> {
        for turn in protocol::turns(&self.state).into_iter().rev() {
            let items = protocol::entities(&turn["items"]);
            for (index, item) in items.iter().enumerate().rev() {
                let completed = index + 1 < items.len()
                    || turn["status"] == "completed"
                    || item["status"] == "completed";
                if !completed {
                    continue;
                }
                let (kind, text) = match item["type"].as_str() {
                    Some("agentMessage" | "assistantMessage") => (
                        "assistant",
                        item["text"].as_str().map(|text| {
                            crate::agents::codex_heartbeat::display_text(text).to_string()
                        }),
                    ),
                    Some("reasoning") => (
                        "thinking",
                        native_text_parts(&item["summary"])
                            .or_else(|| native_text_parts(&item["content"])),
                    ),
                    _ => continue,
                };
                if let Some(text) = text {
                    if let Some(candidate) = crate::agents::observation::LatestText::new(
                        format!(
                            "{}:{}",
                            turn["id"]
                                .as_str()
                                .or_else(|| turn["turnId"].as_str())
                                .unwrap_or(""),
                            item["id"].as_str().unwrap_or("")
                        ),
                        kind,
                        &text,
                        None,
                    ) {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }
}

fn native_text_parts(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str().filter(|text| !text.trim().is_empty()) {
        return Some(text.to_string());
    }
    let parts: Vec<_> = value
        .as_array()?
        .iter()
        .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

#[cfg(all(test, unix))]
tokio::task_local! {
    static TEST_QUEUE: runtime::Installation;
}

#[cfg(all(test, unix))]
pub(crate) async fn with_test_queue<T>(sid: &str, send: impl std::future::Future<Output = T>) -> T {
    let (dir, installation) = runtime::tests::fake_runtime("success");
    let db = rusqlite::Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE threads (id TEXT, archived INTEGER, originator TEXT, source TEXT, rollout_path TEXT)").unwrap();
    db.execute(
        "INSERT INTO threads VALUES (?1,0,'Codex Desktop','vscode',NULL)",
        [sid],
    )
    .unwrap();
    let locks = dir.path().join("thread-writer-locks");
    std::fs::create_dir(&locks).unwrap();
    let lock = std::fs::File::create(locks.join(format!("{sid}.lock"))).unwrap();
    lock.lock().unwrap();
    let result = TEST_QUEUE.scope(installation, send).await;
    let calls = runtime::tests::trace(&dir);
    let mut queued = calls.iter().filter(|c| c["method"] == "thread/queue/add");
    assert_eq!(queued.next().unwrap()["params"]["threadId"], sid);
    assert!(queued.next().is_none());
    result
}

pub struct Bridge {
    connection: tokio::sync::Mutex<Option<Arc<protocol::Connection>>>,
    pub sessions: Mutex<HashMap<String, Session>>,
    pub config: Mutex<Config>,
    error: Mutex<Option<String>>,
    actions: tokio::sync::Mutex<()>,
    nav_gate: tokio::sync::Mutex<()>,
    last_nav_thread: Mutex<Option<actions::Navigation>>,
    last_scan: Mutex<Option<std::time::Instant>>,
    refresh_gate: tokio::sync::Mutex<()>,
    generation: std::sync::atomic::AtomicU64,
}

pub fn shared() -> Arc<Bridge> {
    static BRIDGE: OnceLock<Arc<Bridge>> = OnceLock::new();
    BRIDGE
        .get_or_init(|| {
            Arc::new(Bridge {
                connection: tokio::sync::Mutex::new(None),
                sessions: Mutex::new(HashMap::new()),
                config: Mutex::new(Config::default()),
                error: Mutex::new(None),
                actions: tokio::sync::Mutex::new(()),
                nav_gate: tokio::sync::Mutex::new(()),
                last_nav_thread: Mutex::new(None),
                last_scan: Mutex::new(None),
                refresh_gate: tokio::sync::Mutex::new(()),
                generation: std::sync::atomic::AtomicU64::new(0),
            })
        })
        .clone()
}

pub fn is_desktop_session(record: &Value) -> bool {
    record["terminal"] == "codex-app" || record["desktop"].is_object()
}

pub(crate) fn session_workspace(config: &Config, session_id: &str) -> Option<String> {
    runtime::session_workspace(config, session_id)
}

pub(crate) fn session_title(config: &Config, session_id: &str) -> Option<String> {
    runtime::session_title(config, session_id)
}

pub(crate) fn is_desktop_thread(config: &Config, session_id: &str) -> bool {
    runtime::is_desktop_thread(&runtime::data_home(config), session_id)
}

pub(crate) fn session_manual_title(config: &Config, session_id: &str) -> Option<String> {
    runtime::session_manual_title(config, session_id)
}

impl Bridge {
    pub async fn refresh(self: &Arc<Self>, config: Config) {
        let _refresh = self.refresh_gate.lock().await;
        let enabled = integration_enabled();
        self.refresh_config(&config, enabled).await;
        if enabled {
            if let Err(error) = self.connect_and_scan(&config).await {
                *self.error.lock().unwrap() = Some(error);
            }
        } else {
            *self.error.lock().unwrap() = None;
        }
    }

    async fn refresh_config(&self, config: &Config, enabled: bool) {
        let changed = {
            let mut previous = self.config.lock().unwrap();
            let changed =
                previous.app_path != config.app_path || previous.codex_home != config.codex_home;
            *previous = config.clone();
            changed
        };
        if changed || !enabled {
            self.generation.fetch_add(1, Ordering::SeqCst);
            if let Some(c) = self.connection.lock().await.take() {
                c.close();
            }
            self.sessions.lock().unwrap().clear();
            *self.last_scan.lock().unwrap() = None;
        }
    }

    async fn connect_and_scan(self: &Arc<Self>, config: &Config) -> Result<(), String> {
        let installation = runtime::detect(config)?;
        let mut slot = self.connection.lock().await;
        if slot
            .as_ref()
            .is_none_or(|c| !c.alive.load(Ordering::SeqCst))
        {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let weak = Arc::downgrade(self);
            tokio::spawn(async move {
                while let Some(message) = rx.recv().await {
                    let Some(bridge) = weak.upgrade() else { break };
                    if bridge.generation.load(Ordering::SeqCst) == generation {
                        bridge.event(message);
                    }
                }
            });
            *slot = Some(
                protocol::Connection::connect(&installation.socket.to_string_lossy(), tx).await?,
            );
            for session in self.sessions.lock().unwrap().values_mut() {
                session.connected = false;
                session.owner = None;
                session.revision = None;
            }
        }
        let conn = slot.as_ref().unwrap().clone();
        drop(slot);
        let scan = self
            .last_scan
            .lock()
            .unwrap()
            .is_none_or(|at| at.elapsed() > Duration::from_secs(15));
        if scan {
            let home = installation.home;
            let meta = tokio::task::spawn_blocking(move || runtime::list(&home))
                .await
                .map_err(|e| e.to_string())??;
            let mut sessions = self.sessions.lock().unwrap();
            for row in meta {
                let id = row.id.clone();
                let session = sessions.entry(id).or_default();
                session.meta = Some(row);
                // Stream state can contain a title before its database write becomes visible.
                session.sync_native_title();
            }
            *self.last_scan.lock().unwrap() = Some(std::time::Instant::now());
        }
        let ids: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| !s.connected)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            conn.follow(&id, true).await?;
        }
        *self.error.lock().unwrap() = None;
        Ok(())
    }

    fn event(&self, message: Value) {
        let mut sessions = self.sessions.lock().unwrap();
        if message["type"] == "disconnected" {
            for s in sessions.values_mut() {
                s.connected = false;
                s.owner = None;
                s.revision = None;
                s.error = Some("Codex App disconnected".into());
            }
            return;
        }
        if message["method"] == "client-status-changed"
            && message["params"]["status"] == "disconnected"
        {
            for s in sessions
                .values_mut()
                .filter(|s| s.owner.as_deref() == message["params"]["clientId"].as_str())
            {
                s.connected = false;
                s.owner = None;
                s.revision = None;
            }
            return;
        }
        if message["method"] != "thread-stream-state-changed"
            || message["params"]["hostId"] != "local"
        {
            return;
        }
        let Some(s) = message["params"]["conversationId"]
            .as_str()
            .and_then(|id| sessions.get_mut(id))
        else {
            return;
        };
        let change = &message["params"]["change"];
        let owner = message["sourceClientId"].as_str();
        if owner.is_none() {
            return;
        }
        if s.owner.is_some() && s.owner.as_deref() != owner {
            return;
        }
        let valid = if change["type"] == "snapshot"
            && change["conversationState"]["id"] == message["params"]["conversationId"]
        {
            s.state = Arc::new(change["conversationState"].clone());
            s.owner = owner.map(str::to_owned);
            true
        } else if change["type"] == "patches"
            && s.revision.is_some()
            && change["baseRevision"].as_u64() == s.revision
        {
            protocol::patches(Arc::make_mut(&mut s.state), &change["patches"]).is_ok()
        } else {
            false
        };
        let valid = valid && change["revision"].as_u64().is_some();
        s.connected = valid;
        s.revision = if valid {
            change["revision"].as_u64()
        } else {
            None
        };
        s.error = if valid {
            None
        } else {
            Some("Refreshing desktop snapshot".into())
        };
        if !valid {
            s.owner = None;
        }
        s.sync_native_title();
    }

    pub fn session(&self, id: &str) -> Option<Session> {
        self.sessions.lock().unwrap().get(id).cloned()
    }
    pub fn status(&self) -> Value {
        let config = self.config.lock().unwrap().clone();
        let installation = runtime::detect(&config);
        let sessions = self.sessions.lock().unwrap();
        let connected = self
            .connection
            .try_lock()
            .ok()
            .is_some_and(|c| c.as_ref().is_some_and(|c| c.alive.load(Ordering::SeqCst)));
        json!({"supported":cfg!(target_os="macos"),"enabled":integration_enabled(),"installed":installation.is_ok(),"connected":connected,"installation":installation.as_ref().ok(),"launch":launch_status(false),"error":self.error.lock().unwrap().clone().or_else(||installation.err()),"sessions":sessions.iter().filter_map(|(id,s)|s.meta.as_ref().map(|m|json!({"id":id,"title":m.title,"cwd":m.cwd,"connected":s.connected,"active":s.active(),"error":s.error}))).collect::<Vec<_>>()})
    }
    async fn connection(&self) -> Result<Arc<protocol::Connection>, String> {
        self.connection
            .lock()
            .await
            .clone()
            .filter(|c| c.alive.load(Ordering::SeqCst))
            .ok_or_else(|| "Codex App is not connected".into())
    }

    async fn ensure_ipc_ready(
        self: &Arc<Self>,
        installation: &runtime::Installation,
        config: &Config,
    ) -> Result<(), String> {
        let mut last_error = None;
        let ready = tokio::time::timeout(Duration::from_secs(8), async {
            let _refresh = self.refresh_gate.lock().await;
            self.refresh_config(config, true).await;
            if self.connection().await.is_ok() {
                return Ok(());
            }
            let mut wake = Some(installation.clone());
            loop {
                if !integration_enabled() {
                    return Err("Codex integration was disabled".into());
                }
                // Let an in-flight handshake finish and clean up if the preflight expires.
                let bridge = Arc::clone(self);
                let config = config.clone();
                let scan = tokio::spawn(async move { bridge.connect_and_scan(&config).await });
                if let Err(error) = scan.await.map_err(|e| e.to_string())? {
                    last_error = Some(error);
                }
                if self.connection().await.is_ok() {
                    return Ok(());
                }
                if let Some(installation) = wake.take() {
                    tokio::task::spawn_blocking(move || runtime::open(&installation, None))
                        .await
                        .map_err(|e| e.to_string())??;
                } else {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            }
        })
        .await;
        ready.unwrap_or_else(|_| {
            let error = last_error
                .as_deref()
                .unwrap_or("connection attempt timed out");
            Err(format!(
                "Codex Desktop IPC is unavailable before creating a chat: {error}"
            ))
        })
    }

    pub async fn call(&self, id: &str, method: &str, mut params: Value) -> Result<Value, String> {
        let session = self
            .session(id)
            .filter(|s| s.connected)
            .ok_or("Desktop session is not connected")?;
        params["conversationId"] = json!(id);
        self.connection()
            .await?
            .request(method, params, session.owner.as_deref())
            .await
    }
    pub async fn activate(self: &Arc<Self>, id: &str) -> Result<(), String> {
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid session ID")?;
        if self.session(id).is_none() {
            return Err("Unknown desktop session".into());
        }
        if self.session(id).is_some_and(|s| s.connected) {
            return Ok(());
        }
        let installation = runtime::detect(&self.config.lock().unwrap())?;
        let thread = id.to_string();
        tokio::task::spawn_blocking(move || runtime::open(&installation, Some(&thread)))
            .await
            .map_err(|e| e.to_string())??;
        self.wait_for_session(id, integration_enabled).await
    }

    async fn wait_for_session(
        self: &Arc<Self>,
        id: &str,
        enabled: impl Fn() -> bool,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut last_error = None;
        while tokio::time::Instant::now() < deadline {
            let config = self.config.lock().unwrap().clone();
            if !enabled() {
                return Err("Codex integration was disabled".into());
            }
            if let Ok(conn) = self.connection().await {
                conn.follow(id, true).await?;
            } else if let Err(error) = self.connect_and_scan(&config).await {
                last_error = Some(error);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            if self.session(id).is_some_and(|s| s.connected) {
                return Ok(());
            }
        }
        if self.connection().await.is_err() {
            let message = "Codex Desktop IPC is not connected";
            return Err(match last_error {
                Some(error) => format!("{message}: {error}"),
                None => message.into(),
            });
        }
        Err(
            "Desktop has not loaded this chat. It may have switched pages; no message was sent."
                .into(),
        )
    }

    pub async fn execute(self: &Arc<Self>, op: Operation) -> Result<Value, String> {
        self.execute_with_turn_guard(op, TurnGuard::Any).await
    }

    pub async fn execute_idle(self: &Arc<Self>, op: Operation) -> Result<Value, String> {
        #[cfg(all(test, unix))]
        if let Ok(installation) = TEST_QUEUE.try_with(Clone::clone) {
            let action = actions::Action::load(installation.home.join("action.json"), json!(op))?;
            return self.execute_queue_send(action, installation, op).await;
        }
        self.execute_with_turn_guard(op, TurnGuard::IdleOnly).await
    }

    pub async fn execute_active(self: &Arc<Self>, op: Operation) -> Result<Value, String> {
        self.execute_with_turn_guard(op, TurnGuard::ActiveOnly)
            .await
    }

    async fn execute_with_turn_guard(
        self: &Arc<Self>,
        op: Operation,
        guard: TurnGuard,
    ) -> Result<Value, String> {
        if matches!(op, Operation::Status) {
            self.refresh(crate::config::AppConfig::load_without_secrets().codex_desktop)
                .await;
            return Ok(self.status());
        }
        if let Operation::Open { session_id } = op {
            let installation =
                runtime::detect(&crate::config::AppConfig::load_without_secrets().codex_desktop)?;
            tokio::task::spawn_blocking(move || {
                runtime::open(&installation, session_id.as_deref())
            })
            .await
            .map_err(|e| e.to_string())??;
            return Ok(json!({"status":"opened"}));
        }
        let _guard = self.actions.lock().await;
        let (id, text, files) = match &op {
            Operation::Send {
                id, text, files, ..
            }
            | Operation::Create {
                id, text, files, ..
            } => (id, text.as_str(), files.as_slice()),
            Operation::Stop { id, .. } => (id, "", &[][..]),
            _ => unreachable!(),
        };
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid operation ID")?;
        let folder = crate::paths::state_dir().join("codex-desktop-actions");
        let path = folder.join(format!("{id}.json"));
        let input = serde_json::to_value(&op).map_err(|e| e.to_string())?;
        let mut action = actions::Action::load(path, input)?;
        // A durable receipt takes precedence over changed files, readiness or preferences.
        if let Some(receipt) = action.receipt()? {
            return Ok(receipt);
        }
        let config = crate::config::AppConfig::load_without_secrets().codex_desktop;
        let queue_started =
            action.transport() == Some(CreateTransport::Queue) && action.enqueuing_or_later();
        let validation = (|| {
            if !integration_enabled() {
                return Err("Enable Codex integration in Settings first".to_string());
            }
            if queue_started {
                return Ok(());
            }
            if text.contains('\0') || text.chars().count() > 100000 || files.len() > 20 {
                return Err("Invalid task content".into());
            }
            if !matches!(op, Operation::Stop { .. }) && text.trim().is_empty() && files.is_empty() {
                return Err("Enter a task first".into());
            }
            for file in files {
                if !std::path::Path::new(file).is_absolute()
                    || !std::path::Path::new(file).is_file()
                {
                    return Err(format!("Attachment is unavailable: {file}"));
                }
            }
            if let Operation::Create {
                cwd,
                permission,
                model,
                effort,
                speed,
                ..
            } = &op
            {
                if !std::path::Path::new(cwd).is_absolute() || !std::path::Path::new(cwd).is_dir() {
                    return Err("Select an existing absolute project directory".into());
                }
                if !matches!(permission.as_str(), "agent-default" | "yolo") {
                    return Err("Choose task permissions".into());
                }
                ModelChoice {
                    speed: *speed,
                    ..ModelChoice::new(model.clone(), effort.clone())
                }
                .check_for(crate::agents::AgentKind::Codex)?;
            }
            Ok(())
        })();
        let control = validation.and_then(|()| {
            let result = match action.transport() {
                Some(transport) => {
                    runtime::inspect(&config).map(|installation| runtime::ControlInstallation {
                        installation,
                        transport,
                    })
                }
                None => runtime::inspect_control(&config),
            };
            result.map_err(|reason| reason.text(crate::i18n::Lang::En).to_string())
        });
        let runtime::ControlInstallation {
            installation,
            transport,
        } = match control {
            Ok(control) => control,
            Err(error) if queue_started => return Err(action.describe(&error)),
            Err(error) => return Err(action.fail_before_submit("validation", &error)),
        };
        action.value["transport"] = json!(transport.as_str());
        if transport == CreateTransport::Queue {
            return match &op {
                Operation::Create { .. } => {
                    self.execute_queue_create(action, installation, op).await
                }
                Operation::Send { .. } if matches!(guard, TurnGuard::ActiveOnly) => {
                    Err(action.fail_before_submit("prepare-submit", "The chat is no longer active"))
                }
                Operation::Send { .. } => self.execute_queue_send(action, installation, op).await,
                Operation::Stop { .. } => {
                    Err("Stopping a running Codex Desktop turn is unavailable in queue mode".into())
                }
                _ => unreachable!(),
            };
        }
        if !matches!(op, Operation::Create { .. }) || action.session_id().is_some() {
            self.refresh(config.clone()).await;
        }
        let session_id = match &op {
            Operation::Create {
                cwd,
                permission,
                model,
                effort,
                speed,
                ..
            } => {
                let cwd = cwd.clone();
                let yolo = permission == "yolo";
                let choice = ModelChoice {
                    speed: *speed,
                    ..ModelChoice::new(model.clone(), effort.clone())
                };
                let (updated, id) = create_thread(
                    action,
                    &installation,
                    cwd,
                    yolo,
                    choice,
                    self.ensure_ipc_ready(&installation, &config),
                )
                .await?;
                action = updated;
                id
            }
            Operation::Send { session_id, .. } | Operation::Stop { session_id, .. } => {
                session_id.clone()
            }
            _ => unreachable!(),
        };
        if let Operation::Create { cwd, .. } = &op {
            self.sessions
                .lock()
                .unwrap()
                .entry(session_id.clone())
                .or_default()
                .meta = Some(SessionMeta {
                id: session_id.clone(),
                cwd: cwd.clone(),
                title: text.chars().take(80).collect(),
                manual_title: None,
            });
        }
        if let Err(error) = self.activate(&session_id).await {
            return Err(action.fail_before_submit("activate", &error));
        }
        let s = match self.session(&session_id) {
            Some(session) => session,
            None => return Err(action.fail_before_submit("activate", "Session disappeared")),
        };
        let model_settings = if matches!(op, Operation::Create { .. }) {
            Some(
                action
                    .model_settings()?
                    .ok_or("Missing Codex launch model settings")?,
            )
        } else {
            None
        };
        let intent = match &op {
            Operation::Stop { .. } => ControlIntent::Stop,
            Operation::Create {
                permission, skills, ..
            } => ControlIntent::Create {
                yolo: permission == "yolo",
                model_settings: model_settings.as_ref().unwrap(),
                skills,
            },
            _ => ControlIntent::Inherit(guard),
        };
        let (method, params) = control_request(&s, &session_id, id, text, files, intent)
            .map_err(|error| action.fail_before_submit("prepare-submit", &error))?;
        action
            .submit(&session_id, method, || {
                self.call(&session_id, method, params)
            })
            .await
    }
}

async fn create_thread(
    mut action: actions::Action,
    installation: &runtime::Installation,
    cwd: String,
    yolo: bool,
    choice: ModelChoice,
    preflight: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(actions::Action, String), String> {
    if action.session_id().is_none() {
        preflight
            .await
            .map_err(|error| action.fail_before_submit("preflight", &error))?;
    }
    let installation = installation.clone();
    tokio::task::spawn_blocking(move || {
        let id = action.ensure_thread(&installation, &cwd, yolo, &choice)?;
        Ok((action, id))
    })
    .await
    .map_err(|e| {
        format!("Creation helper failed: {e}. Check the operation receipt before retrying.")
    })?
}

#[derive(Clone, Copy)]
enum TurnGuard {
    Any,
    IdleOnly,
    ActiveOnly,
}

#[derive(Clone, Copy)]
enum ControlIntent<'a> {
    Inherit(TurnGuard),
    Create {
        yolo: bool,
        model_settings: &'a runtime::ModelSettings,
        skills: &'a [CodexSkillInput],
    },
    Stop,
}

pub(super) fn build_input_items(
    text: &str,
    files: &[String],
    skills: &[CodexSkillInput],
) -> Result<Vec<Value>, String> {
    let mut input_text = text.to_string();
    if !files.is_empty() {
        input_text.push_str("\n\nAttached files:\n");
        input_text.push_str(&serde_json::to_string(files).map_err(|e| e.to_string())?);
    }
    let mut input = vec![json!({"type":"text","text":input_text,"text_elements":[]})];
    input.extend(
        skills
            .iter()
            .map(|skill| json!({"type":"skill","name":skill.name,"path":skill.path})),
    );
    for file in files {
        if std::path::Path::new(file)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp"
                )
            })
        {
            input.push(json!({"type":"localImage","path":file}));
        }
    }
    Ok(input)
}

fn control_request(
    session: &Session,
    session_id: &str,
    id: &str,
    text: &str,
    files: &[String],
    intent: ControlIntent<'_>,
) -> Result<(&'static str, Value), String> {
    match intent {
        ControlIntent::Inherit(TurnGuard::IdleOnly) if session.active() => {
            return Err("The chat started another turn".into());
        }
        ControlIntent::Inherit(TurnGuard::ActiveOnly) if !session.active() => {
            return Err("The chat is no longer active".into());
        }
        _ => {}
    }
    Ok(if matches!(intent, ControlIntent::Stop) {
        let turn = protocol::turns(&session.state)
            .into_iter()
            .rev()
            .find(|t| t["status"] == "inProgress")
            .ok_or("No active turn to stop")?;
        (
            "thread-follower-interrupt-turn",
            json!({"mode":"user-stop","expectedTurnId":turn["turnId"]}),
        )
    } else {
        if matches!(intent, ControlIntent::Create { .. }) && session.active() {
            return Err(
                "Created thread already has an active turn. Inspect it before retrying the task."
                    .into(),
            );
        }
        let skills = match intent {
            ControlIntent::Create { skills, .. } => skills,
            _ => &[],
        };
        let input = build_input_items(text, files, skills)?;
        let mut request = json!({"threadId":session_id,"input":input,"clientUserMessageId":id});
        if let ControlIntent::Create {
            yolo,
            model_settings,
            ..
        } = intent
        {
            runtime::apply_thread_settings(&mut request, model_settings, yolo);
        }
        let mut context = json!({"inheritThreadSettings":true,"attachments":[],"commentAttachments":[],"fileAttachments":files.iter().map(|p|json!({"path":p,"label":std::path::Path::new(p).file_name().unwrap_or_default().to_string_lossy()})).collect::<Vec<_>>()});
        if matches!(intent, ControlIntent::Create { .. }) {
            // The App's direct first-turn path requests a native title only for an unnamed
            // thread with a start kind. Ordinary sends keep the existing conversation settings.
            context["threadStartKind"] = json!("default");
        }
        if session.active() {
            (
                "thread-follower-steer-turn",
                json!({"input":input,"clientUserMessageId":id,"restoreMessage":{"request":request,"context":context},"attachments":[]}),
            )
        } else {
            (
                "thread-follower-start-turn",
                json!({"turnStart":{"request":request,"context":context}}),
            )
        }
    })
}

fn save(path: &std::path::Path, value: &Value) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("Invalid operation path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let temporary = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|e| e.to_string())?;
    file.write_all(&serde_json::to_vec(value).map_err(|e| e.to_string())?)
        .and_then(|_| crate::durable_sync::sync_all(&file))
        .map_err(|e| e.to_string())?;
    std::fs::rename(temporary, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::launch::select_target;
    use super::*;
    #[test]
    fn heartbeat_native_views_show_the_status_message() {
        let session = Session {
            state: Arc::new(json!({"turns":[{"turnId":"t", "status":"completed",
            "items":[{"id":"m", "type":"agentMessage", "text":crate::agents::codex_heartbeat::QUIET}]}]})),
            ..Session::default()
        };
        let expected =
            crate::agents::codex_heartbeat::display_text(crate::agents::codex_heartbeat::QUIET);
        assert_eq!(session.latest_text().as_deref(), Some(expected));
        assert_eq!(session.latest_observation_text().unwrap().text, expected);
    }

    #[test]
    fn observation_only_publishes_completed_native_items() {
        let mut session = Session {
            state: Arc::new(json!({"turns":[{"id":"turn","status":"inProgress","items":[
                {"id":"body","type":"agentMessage","text":"Old prose"},
                {"id":"thought","type":"reasoning","summary":["Growing thought"]}
            ]}]})),
            ..Session::default()
        };
        assert_eq!(session.latest_observation_text().unwrap().text, "Old prose");
        session.state = Arc::new(json!({"turns":[{"id":"turn","status":"inProgress","items":[
            {"id":"body","type":"agentMessage","text":"Old prose"},
            {"id":"thought","type":"reasoning","summary":["Completed thought"]},
            {"id":"tool","type":"commandExecution"}
        ]}]}));
        let candidate = session.latest_observation_text().unwrap();
        assert_eq!(candidate.kind, "thinking");
        assert_eq!(candidate.text, "Completed thought");
    }
    pub(super) fn bridge() -> Bridge {
        Bridge {
            connection: tokio::sync::Mutex::new(None),
            sessions: Mutex::new(HashMap::new()),
            config: Mutex::new(Config::default()),
            error: Mutex::new(None),
            actions: tokio::sync::Mutex::new(()),
            nav_gate: tokio::sync::Mutex::new(()),
            last_nav_thread: Mutex::new(None),
            last_scan: Mutex::new(None),
            refresh_gate: tokio::sync::Mutex::new(()),
            generation: std::sync::atomic::AtomicU64::new(0),
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn new_thread_preflight_failure_rejects_before_starting_the_runtime() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("operation.json");
        let input = json!({"id":"test-operation","op":"create","text":"task"});
        let action = actions::Action::load(path.clone(), input.clone()).unwrap();
        let executable = dir.path().join("codex");
        std::fs::write(&executable, "#!/bin/sh\ntouch runtime-started\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let installation = runtime::Installation {
            app: dir.path().into(),
            executable,
            home: dir.path().into(),
            socket: dir.path().join("ipc.sock"),
        };
        let error = "Codex Desktop IPC is unavailable before creating a chat: Connection refused";
        let result = create_thread(
            action,
            &installation,
            dir.path().to_string_lossy().into_owned(),
            false,
            ModelChoice::default(),
            std::future::ready(Err(error.into())),
        )
        .await;

        assert!(result.err().unwrap().starts_with(error));
        let saved = actions::Action::load(path, input).unwrap();
        assert_eq!(saved.value["status"], "rejected");
        assert_eq!(saved.value["failure"]["stage"], "preflight");
        assert!(saved.session_id().is_none());
        assert!(saved.receipt().unwrap().is_none());
        assert!(!dir.path().join("runtime-started").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn activate_timeout_reports_the_last_ipc_connection_error() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            app_path: dir
                .path()
                .join("Missing.app")
                .to_string_lossy()
                .into_owned(),
            ..Config::default()
        };
        let expected = runtime::detect(&config).err().unwrap();
        let bridge = Arc::new(bridge());
        *bridge.config.lock().unwrap() = config;
        bridge
            .sessions
            .lock()
            .unwrap()
            .insert("s".into(), Session::default());

        let started = tokio::time::Instant::now();
        let error = bridge.wait_for_session("s", || true).await.unwrap_err();
        assert_eq!(started.elapsed(), Duration::from_secs(20));
        assert_eq!(
            error,
            format!("Codex Desktop IPC is not connected: {expected}")
        );
    }

    fn snapshot(owner: &str, version: u64, revision: Value) -> Value {
        json!({"method":"thread-stream-state-changed","version":version,"sourceClientId":owner,"params":{"hostId":"local","conversationId":"s","change":{"type":"snapshot","revision":revision,"conversationState":{"id":"s","threadRuntimeStatus":{"type":"idle"}}}}})
    }
    #[test]
    fn active_only_refuses_to_prepare_a_start_turn_for_an_idle_chat() {
        let session = Session {
            connected: true,
            state: Arc::new(json!({"threadRuntimeStatus":{"type":"idle"}})),
            ..Session::default()
        };
        let result = control_request(
            &session,
            "thread",
            "operation",
            "task",
            &[],
            ControlIntent::Inherit(TurnGuard::ActiveOnly),
        );
        assert_eq!(result.unwrap_err(), "The chat is no longer active");
    }

    #[test]
    fn control_requests_preserve_target_message_id_attachments_and_expected_turn() {
        let mut session = Session {
            connected: true,
            state: Arc::new(json!({"threadRuntimeStatus":{"type":"idle"}})),
            ..Session::default()
        };
        let files = vec!["/tmp/document.md".into(), "/tmp/image.PNG".into()];
        let (method, params) = control_request(
            &session,
            "thread",
            "operation",
            "task",
            &files,
            ControlIntent::Inherit(TurnGuard::Any),
        )
        .unwrap();
        assert_eq!(method, "thread-follower-start-turn");
        let request = &params["turnStart"]["request"];
        assert_eq!(request["threadId"], "thread");
        assert_eq!(request["clientUserMessageId"], "operation");
        assert_eq!(
            request["input"][1],
            json!({"type":"localImage","path":"/tmp/image.PNG"})
        );
        assert!(request["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("/tmp/document.md"));
        assert_eq!(
            params["turnStart"]["context"]["inheritThreadSettings"],
            true
        );
        assert!(params["turnStart"]["context"]
            .get("threadStartKind")
            .is_none());
        session.state = Arc::new(
            json!({"threadRuntimeStatus":{"type":"active"},"turnHistory":{"kind":"canonical","history":[{"turnId":"current","status":"inProgress","items":[]}]}}),
        );
        let (method, steer) = control_request(
            &session,
            "thread",
            "operation",
            "task",
            &files,
            ControlIntent::Inherit(TurnGuard::Any),
        )
        .unwrap();
        assert_eq!(method, "thread-follower-steer-turn");
        assert_eq!(steer["restoreMessage"]["request"], *request);
        assert_eq!(steer["clientUserMessageId"], "operation");
        let (method, stop) =
            control_request(&session, "thread", "stop", "", &[], ControlIntent::Stop).unwrap();
        assert_eq!(method, "thread-follower-interrupt-turn");
        assert_eq!(stop["expectedTurnId"], "current");
        assert!(control_request(
            &Session::default(),
            "thread",
            "stop",
            "",
            &[],
            ControlIntent::Stop
        )
        .is_err());
    }

    #[test]
    fn yolo_first_turn_overrides_app_resumed_workspace_permissions() {
        let model_settings = runtime::ModelSettings {
            speed: None,
            model: "configured-model".into(),
            reasoning_effort: "max".into(),
        };
        let mut session = Session {
            connected: true,
            state: Arc::new(json!({
                "threadRuntimeStatus":{"type":"idle"},
                "currentPermissions":{
                    "approvalPolicy":"on-request",
                    "activePermissionProfile":{"id":":workspace"},
                    "sandboxPolicy":{"type":"workspaceWrite","networkAccess":false}
                }
            })),
            ..Session::default()
        };
        let (method, params) = control_request(
            &session,
            "created",
            "operation",
            "task",
            &[],
            ControlIntent::Create {
                yolo: true,
                model_settings: &model_settings,
                skills: &[],
            },
        )
        .unwrap();
        assert_eq!(method, "thread-follower-start-turn");
        let request = &params["turnStart"]["request"];
        let schema: Value =
            serde_json::from_str(include_str!("fixtures/turn-start-contract.json")).unwrap();
        assert!(schema["definitions"]["AskForApproval"]["oneOf"][0]["enum"]
            .as_array()
            .unwrap()
            .contains(&request["approvalPolicy"]));
        assert!(schema["definitions"]["SandboxPolicy"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .any(|variant| {
                variant["properties"]["type"]["enum"]
                    .as_array()
                    .is_some_and(|values| values.contains(&request["sandboxPolicy"]["type"]))
            }));
        assert_eq!(request["approvalPolicy"], "never");
        assert_eq!(request["sandboxPolicy"], json!({"type":"dangerFullAccess"}));
        assert!(request.get("permissions").is_none());
        assert_eq!(request["threadId"], "created");
        assert_eq!(request["clientUserMessageId"], "operation");
        // Ordinary sends and default launches must inherit even after a YOLO launch.
        for policy in ["workspaceWrite", "dangerFullAccess"] {
            session.state = Arc::new(json!({"threadRuntimeStatus":{"type":"idle"},
                "currentPermissions":{"sandboxPolicy":{"type":policy}}}));
            let (_, inherited) = control_request(
                &session,
                "created",
                "send",
                "next",
                &[],
                ControlIntent::Inherit(TurnGuard::Any),
            )
            .unwrap();
            let inherited = &inherited["turnStart"]["request"];
            assert!(inherited.get("approvalPolicy").is_none());
            assert!(inherited.get("sandboxPolicy").is_none());
            assert!(inherited.get("permissions").is_none());
            assert!(inherited.get("model").is_none());
            assert!(inherited.get("effort").is_none());
            assert!(inherited.get("collaborationMode").is_none());
        }
        session.state = Arc::new(json!({"threadRuntimeStatus":{"type":"active"}}));
        assert!(control_request(
            &session,
            "created",
            "operation",
            "task",
            &[],
            ControlIntent::Create {
                yolo: true,
                model_settings: &model_settings,
                skills: &[],
            },
        )
        .is_err());
    }

    #[test]
    fn first_turn_carries_launch_defaults_over_the_apps_empty_collaboration_mode() {
        let settings = runtime::ModelSettings {
            speed: None,
            model: "configured-model".into(),
            reasoning_effort: "max".into(),
        };
        let mut session = Session {
            connected: true,
            state: Arc::new(json!({
                "threadRuntimeStatus":{"type":"idle"},
                "latestCollaborationMode":{"mode":"default","settings":{"model":"configured-model","reasoning_effort":null}}
            })),
            ..Session::default()
        };
        let schema: Value =
            serde_json::from_str(include_str!("fixtures/model-settings-contract.json")).unwrap();
        for yolo in [false, true] {
            let (_, params) = control_request(
                &session,
                "created",
                "operation",
                "task",
                &[],
                ControlIntent::Create {
                    yolo,
                    model_settings: &settings,
                    skills: &[],
                },
            )
            .unwrap();
            assert_eq!(params["turnStart"]["context"]["threadStartKind"], "default");
            let request = &params["turnStart"]["request"];
            for field in ["model", "effort", "collaborationMode"] {
                assert!(schema["turnStartProperties"].get(field).is_some());
            }
            let mode = &request["collaborationMode"];
            assert!(schema["definitions"]["ModeKind"]["enum"]
                .as_array()
                .unwrap()
                .contains(&mode["mode"]));
            for field in mode["settings"].as_object().unwrap().keys() {
                assert!(schema["definitions"]["Settings"]["properties"]
                    .get(field)
                    .is_some());
            }
            assert_eq!(request["model"], "configured-model");
            assert_eq!(request["effort"], "max");
            assert_eq!(mode["settings"]["model"], request["model"]);
            assert_eq!(mode["settings"]["reasoning_effort"], request["effort"]);
            assert_eq!(mode["settings"]["developer_instructions"], Value::Null);
            if !yolo {
                assert!(request.get("approvalPolicy").is_none());
                assert!(request.get("sandboxPolicy").is_none());
            }
        }
        session.state = Arc::new(json!({"threadRuntimeStatus":{"type":"active"}}));
        assert!(control_request(
            &session,
            "created",
            "operation",
            "task",
            &[],
            ControlIntent::Create {
                yolo: false,
                model_settings: &settings,
                skills: &[],
            }
        )
        .is_err());
    }

    #[test]
    fn create_skill_inputs_follow_text_in_order_and_keep_local_images() {
        let skills = [
            CodexSkillInput {
                name: "review".into(),
                path: "/fixture/review/SKILL.md".into(),
            },
            CodexSkillInput {
                name: "test".into(),
                path: "/fixture/test/SKILL.md".into(),
            },
        ];
        let (_, params) = control_request(
            &Session::default(),
            "thread",
            "operation",
            "$review $test",
            &["/fixture/photo.png".into()],
            ControlIntent::Create {
                yolo: false,
                model_settings: &runtime::ModelSettings {
                    model: "model".into(),
                    reasoning_effort: "high".into(),
                    speed: None,
                },
                skills: &skills,
            },
        )
        .unwrap();
        assert_eq!(
            params["turnStart"]["request"]["input"],
            json!([
                {"type": "text", "text": "$review $test\n\nAttached files:\n[\"/fixture/photo.png\"]", "text_elements": []},
                {"type": "skill", "name": "review", "path": "/fixture/review/SKILL.md"},
                {"type": "skill", "name": "test", "path": "/fixture/test/SKILL.md"},
                {"type": "localImage", "path": "/fixture/photo.png"},
            ])
        );
        let mut operation = Operation::Create {
            cwd: "/fixture".into(),
            text: "$review $test".into(),
            files: vec![],
            permission: "agent-default".into(),
            id: "operation".into(),
            model: None,
            effort: None,
            speed: None,
            skills: skills.to_vec(),
        };
        let input = serde_json::to_value(&operation).unwrap();
        assert_eq!(input["skills"], json!(skills));
        if let Operation::Create { skills, .. } = &mut operation {
            skills.reverse();
        }
        assert_ne!(input, serde_json::to_value(&operation).unwrap());
    }

    #[test]
    fn desktop_origin_remains_identifiable_when_disconnected() {
        assert!(is_desktop_session(
            &json!({"terminal":"codex-app","desktop":{"connected":false}})
        ));
        assert!(is_desktop_session(&json!({"terminal":"codex-app"})));
        assert!(!is_desktop_session(&json!({"terminal":"Terminal.app"})));
    }
    #[test]
    fn preference_selects_available_runtime_without_a_connection_requirement() {
        use LaunchTarget::{Desktop, Terminal};
        for (desktop, terminal, prefer_app, prefer_cli) in [
            (true, true, Some(Desktop), Some(Terminal)),
            (true, false, Some(Desktop), Some(Desktop)),
            (false, true, Some(Terminal), Some(Terminal)),
            (false, false, None, None),
        ] {
            assert_eq!(select_target(Desktop, desktop, terminal), prefer_app);
            assert_eq!(select_target(Terminal, desktop, terminal), prefer_cli);
        }
    }
    #[test]
    fn preference_defaults_to_desktop_and_survives_config_roundtrip() {
        assert_eq!(Config::default().launch_preference, LaunchTarget::Desktop);
        let legacy: Config =
            serde_json::from_value(json!({"enabled":false,"defaultLaunch":"terminal"})).unwrap();
        assert_eq!(legacy.launch_preference, LaunchTarget::Desktop);
        let value: Config = serde_json::from_value(json!({"launchPreference":"terminal"})).unwrap();
        assert_eq!(value.launch_preference, LaunchTarget::Terminal);
        assert_eq!(
            serde_json::from_value::<Config>(serde_json::to_value(&value).unwrap()).unwrap(),
            value
        );
    }
    #[test]
    fn create_operations_carry_a_model_choice_only_when_there_is_one() {
        let create = |model: Option<&str>, effort: Option<&str>| Operation::Create {
            speed: None,
            skills: Vec::new(),
            cwd: "/project".into(),
            text: "task".into(),
            files: Vec::new(),
            permission: "agent-default".into(),
            id: "operation".into(),
            model: model.map(str::to_string),
            effort: effort.map(str::to_string),
        };
        // Without a choice the operation (and so the durable receipt's input) is exactly what it
        // was before the fields existed.
        let plain = json!({
            "op":"create","cwd":"/project","text":"task","files":[],
            "permission":"agent-default","id":"operation"
        });
        assert_eq!(serde_json::to_value(create(None, None)).unwrap(), plain);
        // A sender that predates the fields still parses.
        assert!(matches!(
            serde_json::from_value::<Operation>(plain.clone()).unwrap(),
            Operation::Create {
                model: None,
                effort: None,
                speed: None,
                ..
            }
        ));

        let mut chosen = plain;
        chosen["model"] = json!("model-a");
        chosen["effort"] = json!("high");
        assert_eq!(
            serde_json::to_value(create(Some("model-a"), Some("high"))).unwrap(),
            chosen
        );
        match serde_json::from_value::<Operation>(chosen).unwrap() {
            Operation::Create { model, effort, .. } => {
                assert_eq!(model.as_deref(), Some("model-a"));
                assert_eq!(effort.as_deref(), Some("high"));
            }
            _ => panic!("expected a create operation"),
        }
    }

    #[test]
    fn owner_and_revision_must_match_across_stream_versions() {
        let b = bridge();
        b.sessions
            .lock()
            .unwrap()
            .insert("s".into(), Session::default());
        b.event(snapshot("owner", 11, json!(1)));
        assert!(b.session("s").unwrap().connected);
        b.event(snapshot("impostor", 11, json!(2)));
        assert_eq!(b.session("s").unwrap().revision, Some(1));
        b.event(json!({"method":"thread-stream-state-changed","version":11,"sourceClientId":"owner","params":{"hostId":"local","conversationId":"s","change":{"type":"patches","baseRevision":0,"revision":2,"patches":[]}}}));
        assert!(!b.session("s").unwrap().connected);
        assert!(b.session("s").unwrap().owner.is_none());
        b.event(snapshot("new-owner", 13, json!(5)));
        assert!(b.session("s").unwrap().connected);
        assert_eq!(b.session("s").unwrap().revision, Some(5));
        b.event(snapshot("new-owner", 13, Value::Null));
        assert!(!b.session("s").unwrap().connected);
    }

    #[test]
    fn native_titles_replace_placeholders_and_only_valid_owner_updates_are_used() {
        let b = bridge();
        b.sessions.lock().unwrap().insert(
            "s".into(),
            Session {
                meta: Some(SessionMeta {
                    id: "s".into(),
                    title: "Original task description".into(),
                    manual_title: None,
                    cwd: "/project".into(),
                }),
                ..Session::default()
            },
        );
        let title = || b.session("s").unwrap().meta.unwrap().title;
        let mut native = snapshot("owner", 11, json!(1));
        native["params"]["change"]["conversationState"]["title"] = json!("Generated title");
        b.event(native);
        assert_eq!(title(), "Generated title");
        let patch = |owner: &str, base: u64, revision: u64, title: &str| {
            json!({"method":"thread-stream-state-changed","version":13,"sourceClientId":owner,
                "params":{"hostId":"local","conversationId":"s","change":{
                    "type":"patches","baseRevision":base,"revision":revision,
                    "patches":[{"op":"replace","path":"/title","value":title}]}}})
        };
        b.event(patch("impostor", 1, 2, "Wrong owner"));
        assert_eq!(title(), "Generated title");
        b.event(patch("owner", 1, 2, "My manual name"));
        assert_eq!(title(), "My manual name");
        {
            let mut sessions = b.sessions.lock().unwrap();
            let session = sessions.get_mut("s").unwrap();
            session.meta.as_mut().unwrap().title = "Stale database title".into();
            session.sync_native_title();
        }
        assert_eq!(title(), "My manual name");
        b.event(patch("owner", 0, 3, "Wrong revision"));
        assert!(!b.session("s").unwrap().connected);
        assert_eq!(title(), "My manual name");
    }
    #[test]
    fn ledger_preserves_unknown_outcomes_and_private_files() {
        let dir = std::env::temp_dir().join(format!("askhuman-ledger-{}", uuid::Uuid::new_v4()));
        let path = dir.join("operation.json");
        let unknown = json!({"status":"unknown","sessionId":"existing","input":{"text":"task"}});
        save(&path, &unknown).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(),
            unknown
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agents::model_catalog::TaskSpeed;

    #[test]
    fn app_handoff_keeps_the_explicit_speed_in_the_first_turn() {
        for speed in [TaskSpeed::Standard, TaskSpeed::Fast] {
            let settings = runtime::ModelSettings {
                model: "a".into(),
                reasoning_effort: "high".into(),
                speed: Some(speed),
            };
            let (_, value) = control_request(
                &Session::default(),
                "thread",
                "operation",
                "task",
                &[],
                ControlIntent::Create {
                    yolo: false,
                    model_settings: &settings,
                    skills: &[],
                },
            )
            .unwrap();
            assert_eq!(
                value["turnStart"]["request"]["serviceTier"],
                speed.service_tier()
            );
            assert_eq!(
                value["turnStart"]["request"]["collaborationMode"]["settings"]["reasoning_effort"],
                "high"
            );
        }
        let (_, ordinary) = control_request(
            &Session::default(),
            "thread",
            "operation",
            "message",
            &[],
            ControlIntent::Inherit(TurnGuard::Any),
        )
        .unwrap();
        assert!(ordinary["turnStart"]["request"]
            .get("serviceTier")
            .is_none());
    }
}
