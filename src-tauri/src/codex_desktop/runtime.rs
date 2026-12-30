//! Local app discovery, read-only metadata, and short-lived thread creation.
use super::{Config, SessionMeta, UnavailableReason};
use crate::agents::model_catalog::ModelChoice;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub app: PathBuf,
    pub executable: PathBuf,
    pub home: PathBuf,
    pub socket: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CreateTransport {
    LegacyIpc,
    Queue,
}

impl CreateTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegacyIpc => "legacy-ipc",
            Self::Queue => "queue",
        }
    }
}

#[derive(Clone)]
pub struct ControlInstallation {
    pub installation: Installation,
    pub transport: CreateTransport,
}

pub fn detect(config: &Config) -> Result<Installation, String> {
    inspect(config).map_err(|reason| reason.text(crate::i18n::Lang::En).to_string())
}

// The legacy IPC router was removed in this release (openai/codex#64378 and #63037).
const IPC_REMOVED_MIN_VERSION: (u64, u64, u64) = (26, 1117, 31558);
const QUEUE_MIN_CLI_VERSION: (u64, u64, u64) = (0, 148, 0);

pub fn detect_for_control(config: &Config) -> Result<Installation, String> {
    inspect_for_control(config).map_err(|reason| reason.text(crate::i18n::Lang::En).to_string())
}

pub fn inspect_for_control(config: &Config) -> Result<Installation, UnavailableReason> {
    inspect_control(config).map(|control| control.installation)
}

pub fn inspect_control(config: &Config) -> Result<ControlInstallation, UnavailableReason> {
    let installation = inspect(config)?;
    #[cfg(unix)]
    if std::os::unix::net::UnixStream::connect(&installation.socket).is_ok() {
        return Ok(ControlInstallation {
            installation,
            transport: CreateTransport::LegacyIpc,
        });
    }
    let transport = if bundle_version(&installation.app.join("Contents/Info.plist"))
        .is_some_and(|version| version >= IPC_REMOVED_MIN_VERSION)
    {
        if !bundled_cli_version(&installation.executable)
            .is_some_and(|version| version >= QUEUE_MIN_CLI_VERSION)
        {
            return Err(UnavailableReason::AppIpcUnavailable);
        }
        CreateTransport::Queue
    } else {
        CreateTransport::LegacyIpc
    };
    Ok(ControlInstallation {
        installation,
        transport,
    })
}

fn bundled_cli_version(executable: &Path) -> Option<(u64, u64, u64)> {
    type Cache = HashMap<(PathBuf, Option<SystemTime>, u64), Option<(u64, u64, u64)>>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let metadata = executable.metadata().ok()?;
    let key = (
        executable.to_path_buf(),
        metadata.modified().ok(),
        metadata.len(),
    );
    let mut cache = CACHE.get_or_init(Mutex::default).lock().unwrap();
    *cache.entry(key).or_insert_with(|| {
        let output = Command::new(executable)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        std::str::from_utf8(&output.stdout)
            .ok()?
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .find_map(|token| {
                let mut parts = token.trim_matches('.').split('.');
                Some((
                    parts.next()?.parse().ok()?,
                    parts.next()?.parse().ok()?,
                    parts.next()?.parse().ok()?,
                ))
            })
    })
}

fn bundle_version(plist: &Path) -> Option<(u64, u64, u64)> {
    #[cfg(test)]
    tests::PLIST_READS.set(tests::PLIST_READS.get() + 1);
    let bytes = std::fs::read(plist).ok()?;
    if bytes.starts_with(b"bplist") {
        let output = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :CFBundleShortVersionString"])
            .arg(plist)
            .output()
            .ok()?;
        return if output.status.success() {
            parse_version(std::str::from_utf8(&output.stdout).ok()?)
        } else {
            None
        };
    }
    let xml = std::str::from_utf8(&bytes).ok()?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, options).ok()?;
    let dict = doc.root_element().first_element_child()?;
    let key = dict.children().find(|node| {
        node.has_tag_name("key")
            && node
                .text()
                .is_some_and(|text| text.trim() == "CFBundleShortVersionString")
    })?;
    let value = key.next_sibling_element()?;
    if value.has_tag_name("string") {
        parse_version(value.text()?)
    } else {
        None
    }
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let version = version.trim();
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    for part in parts {
        part.parse::<u64>().ok()?;
    }
    Some((major, minor, patch))
}

pub fn inspect(config: &Config) -> Result<Installation, UnavailableReason> {
    if !cfg!(target_os = "macos") {
        return Err(UnavailableReason::UnsupportedPlatform);
    }
    let apps = if config.app_path.trim().is_empty() {
        vec![
            PathBuf::from("/Applications/Codex.app"),
            PathBuf::from("/Applications/ChatGPT.app"),
            crate::paths::home().join("Applications/Codex.app"),
            crate::paths::home().join("Applications/ChatGPT.app"),
        ]
    } else {
        vec![PathBuf::from(config.app_path.trim())]
    };
    let app_detected = apps.iter().any(|app| app.is_dir());
    let (app, executable) = apps
        .into_iter()
        .find_map(|app| {
            [
                "Contents/Resources/codex-cli/bin/codex",
                "Contents/Resources/codex",
                "Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
            ]
            .iter()
            .map(|s| app.join(s))
            .find(|p| p.is_file())
            .map(|exe| (app, exe))
        })
        .ok_or(if app_detected {
            UnavailableReason::AppRuntimeMissing
        } else {
            UnavailableReason::AppNotDetected
        })?;
    let home = data_home(config);
    if !home.is_absolute() || !home.is_dir() {
        return Err(UnavailableReason::AppDataUnavailable);
    }
    Ok(Installation {
        socket: home.join("ipc/ipc.sock"),
        app,
        executable,
        home,
    })
}

pub(super) fn data_home(config: &Config) -> PathBuf {
    if config.codex_home.trim().is_empty() {
        std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::paths::home().join(".codex"))
    } else {
        PathBuf::from(config.codex_home.trim())
    }
}

fn thread_database(home: &Path) -> Result<rusqlite::Connection, String> {
    #[cfg(test)]
    tests::DB_OPENS.set(tests::DB_OPENS.get() + 1);
    let mut databases: Vec<_> = std::fs::read_dir(home)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                n.to_string_lossy().starts_with("state_")
                    && n.to_string_lossy().ends_with(".sqlite")
            })
        })
        .collect();
    databases.sort_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
    let database = databases
        .last()
        .ok_or("No Codex thread database was found")?;
    open_read_only(database)
}

fn open_read_only(path: &Path) -> Result<rusqlite::Connection, String> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_millis(300))
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn has_name_column(conn: &rusqlite::Connection) -> Result<bool, String> {
    let columns: Vec<String> = conn
        .prepare("PRAGMA table_info(threads)")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(columns.iter().any(|c| c == "name"))
}

/// One read-only connection and schema check per batch of exact thread lookups.
pub(crate) struct ThreadTitles {
    conn: rusqlite::Connection,
    has_name: bool,
}

impl Config {
    pub(crate) fn thread_titles(&self) -> Option<ThreadTitles> {
        let home = data_home(self);
        if !home.is_absolute() {
            return None;
        }
        let conn = thread_database(&home).ok()?;
        let has_name = has_name_column(&conn).ok()?;
        Some(ThreadTitles { conn, has_name })
    }
}

impl ThreadTitles {
    fn lookup(&self, sql: &str, session_id: &str) -> Option<String> {
        let mut statement = self.conn.prepare_cached(sql).ok()?;
        let title: Option<String> = statement.query_row([session_id], |row| row.get(0)).ok()?;
        let title = title.as_deref()?.trim();
        (!title.is_empty()).then(|| title.to_string())
    }

    pub(crate) fn title(&self, session_id: &str) -> Option<String> {
        let sql = if self.has_name {
            "SELECT COALESCE(NULLIF(TRIM(name),''),title) FROM threads WHERE id=?1"
        } else {
            "SELECT title FROM threads WHERE id=?1"
        };
        self.lookup(sql, session_id)
    }

    /// Desktop stores both generated and manual names here. The title can be the first request.
    pub(crate) fn manual_title(&self, session_id: &str) -> Option<String> {
        if !self.has_name {
            return None;
        }
        self.lookup("SELECT name FROM threads WHERE id=?1", session_id)
    }
}

/// Read the persisted name for an exact session without discovery limits or a live app connection.
pub(super) fn session_title(config: &Config, session_id: &str) -> Option<String> {
    if session_id.trim().is_empty() {
        return None;
    }
    config.thread_titles()?.title(session_id)
}

/// Read only the named title column (`threads.name`) for an exact Codex session.
pub(super) fn session_manual_title(config: &Config, session_id: &str) -> Option<String> {
    if session_id.trim().is_empty() {
        return None;
    }
    config.thread_titles()?.manual_title(session_id)
}

/// The persisted selection for this thread, independent of the global defaults.
pub(crate) fn session_model(home: &Path, session_id: &str) -> Option<(String, Option<String>)> {
    if !home.is_absolute() {
        return None;
    }
    thread_database(home)
        .ok()?
        .query_row(
            "SELECT NULLIF(TRIM(model), ''), NULLIF(TRIM(reasoning_effort), '') FROM threads WHERE id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()
}

pub(super) fn session_workspace(config: &Config, session_id: &str) -> Option<String> {
    let home = data_home(config);
    if !home.is_absolute() || session_id.trim().is_empty() {
        return None;
    }
    let conn = thread_database(&home).ok()?;
    let cwd: String = conn
        .query_row("SELECT cwd FROM threads WHERE id=?1", [session_id], |row| {
            row.get(0)
        })
        .ok()?;
    (!cwd.trim().is_empty()).then_some(cwd)
}

pub fn list(home: &Path) -> Result<Vec<SessionMeta>, String> {
    let conn = thread_database(home)?;
    let has_name = has_name_column(&conn)?;
    let title = if has_name {
        "COALESCE(NULLIF(TRIM(name),''),title,'')"
    } else {
        "COALESCE(title,'')"
    };
    let manual = if has_name {
        "NULLIF(TRIM(name),'')"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT id, {title}, {manual}, cwd FROM threads WHERE {DESKTOP_THREAD} ORDER BY updated_at DESC LIMIT 24"
    );
    let mut statement = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| {
            let manual_title: Option<String> = r.get(2)?;
            Ok(SessionMeta {
                id: r.get(0)?,
                title: r.get(1)?,
                manual_title: manual_title
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                cwd: r.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

const DESKTOP_THREAD: &str = "archived=0 AND (originator IN ('Codex Desktop','codex_work_desktop','codex_mobile_bridge','askhuman') OR (originator IS NULL AND source='vscode')) AND COALESCE(source,'') NOT LIKE '%subagent%'";

pub fn is_desktop_thread(home: &Path, session_id: &str) -> bool {
    thread_database(home).is_ok_and(|conn| {
        conn.query_row(
            &format!("SELECT 1 FROM threads WHERE id=?1 AND {DESKTOP_THREAD} LIMIT 1"),
            [session_id],
            |_| Ok(()),
        )
        .is_ok()
    })
}

/// One indexed read for the requested IDs, including older threads outside the recent list.
pub(super) fn desktop_threads(home: &Path, ids: &[&str]) -> Option<HashSet<String>> {
    if ids.is_empty() {
        return Some(HashSet::new());
    }
    let conn = thread_database(home).ok()?;
    let mut found = HashSet::new();
    for chunk in ids.chunks(500) {
        let params = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id FROM threads WHERE id IN ({params}) AND {DESKTOP_THREAD}"
            ))
            .ok()?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk), |row| row.get(0))
            .ok()?;
        for row in rows {
            found.insert(row.ok()?);
        }
    }
    Some(found)
}

pub fn thread_writer_locked(home: &Path, session_id: &str) -> bool {
    let path = home
        .join("thread-writer-locks")
        .join(format!("{session_id}.lock"));
    let Ok(file) = File::open(path) else {
        return false;
    };
    // Dropping the file releases the shared lock on success.
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

pub fn thread_rollout_path(home: &Path, session_id: &str) -> Option<PathBuf> {
    thread_database(home)
        .ok()?
        .query_row(
            "SELECT rollout_path FROM threads WHERE id=?1",
            [session_id],
            |row| row.get::<_, String>(0).map(PathBuf::from),
        )
        .ok()
}

pub fn find_queued_submission(
    home: &Path,
    thread_id: &str,
    client_id: &str,
) -> Result<Option<String>, String> {
    let path = home.join("queue_1.sqlite");
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let conn = open_read_only(&path)?;
    let mut stmt = conn
        .prepare("SELECT id, payload_json FROM queued_items WHERE thread_id=?1")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([thread_id]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let payload: String = row.get(1).map_err(|e| e.to_string())?;
        let payload: Value = serde_json::from_str(&payload).map_err(|e| e.to_string())?;
        if payload["UserInput"]["client_id"] == client_id {
            return row.get(0).map(Some).map_err(|e| e.to_string());
        }
    }
    Ok(None)
}

pub fn rollout_has_client_message(path: &Path, client_id: &str) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .any(|line| {
            let Ok(entry) = serde_json::from_str::<Value>(&line) else {
                return false;
            };
            let payload = &entry["payload"];
            entry["type"] == "event_msg"
                && match payload["type"].as_str() {
                    Some("item_completed") => {
                        payload["item"]["type"] == "UserMessage"
                            && payload["item"]["client_id"] == client_id
                    }
                    Some("user_message") => payload["client_id"] == client_id,
                    _ => false,
                }
        })
}

pub fn initial_title(text: &str, files: &[String]) -> String {
    if let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) {
        return line.chars().take(80).collect();
    }
    files
        .first()
        .and_then(|file| Path::new(file).file_name())
        .map_or_else(
            || "New task".into(),
            |name| name.to_string_lossy().into_owned(),
        )
}

pub fn open(installation: &Installation, id: Option<&str>) -> Result<(), String> {
    let mut command = Command::new("/usr/bin/open");
    command.arg("-a").arg(&installation.app);
    if let Some(id) = id {
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid session ID")?;
        command.arg(format!("codex://threads/{id}"));
    }
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Could not open Codex App".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CreationOutcome {
    Rejected,
    Created,
    Unknown,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationError {
    pub message: String,
    pub stage: String,
    pub method: Option<String>,
    pub code: Option<i64>,
    pub session_id: Option<String>,
    pub outcome: CreationOutcome,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSettings {
    pub model: String,
    pub reasoning_effort: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<crate::agents::model_catalog::TaskSpeed>,
}

/// The model and effort a new thread starts with: what the user picked, else what Codex's own
/// configuration says, else what its model catalog calls the default. Pages through `model/list`
/// whenever something has to be looked up.
///
/// With a default `choice` this is exactly what Codex would do on its own. A picked model must
/// be in the catalog; a picked effort must be one that model offers; and an effort left to the
/// configuration is only kept for a picked model that offers it, otherwise that model's own
/// default is used (the configured one would make the thread fail to start).
fn resolve_model_settings<E>(
    config: &Value,
    choice: &ModelChoice,
    mut list_models: impl FnMut(Option<String>) -> Result<Value, E>,
    invalid: impl Fn(String) -> E,
) -> Result<ModelSettings, E> {
    let config = config["config"]
        .as_object()
        .ok_or_else(|| invalid("Codex did not return an effective configuration".into()))?;
    let configured = |key: &str| -> Result<Option<String>, E> {
        match config.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.clone())),
            _ => Err(invalid(format!("Invalid Codex configuration field: {key}"))),
        }
    };
    let configured_model = configured("model")?;
    let configured_effort = configured("model_reasoning_effort")?;
    if choice.model.is_none()
        && choice.effort.is_none()
        && choice.speed != Some(crate::agents::model_catalog::TaskSpeed::Fast)
    {
        if let (Some(model), Some(reasoning_effort)) = (&configured_model, &configured_effort) {
            return Ok(ModelSettings {
                model: model.clone(),
                reasoning_effort: reasoning_effort.clone(),
                speed: choice.speed,
            });
        }
    }
    let wanted = choice.model.clone().or(configured_model);
    let selected = find_catalog_entry(&mut list_models, &invalid, |entry| match &wanted {
        Some(model) => entry["model"] == *model || entry["id"] == *model,
        None => entry["isDefault"] == true,
    })?
    .ok_or_else(|| {
        invalid(if choice.model.is_some() {
            "Codex does not offer the selected model".into()
        } else {
            "Codex's model catalog could not resolve the launch defaults".into()
        })
    })?;
    let model = wanted
        .or_else(|| selected["model"].as_str().map(str::to_owned))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("Codex did not identify its default model".into()))?;
    if let Some(speed) = choice.speed {
        let speeds = crate::agents::model_catalog::SpeedCatalog::from_entries(
            std::slice::from_ref(&selected),
        )
        .ok_or_else(|| invalid("Codex does not advertise speed controls".into()))?;
        if speed == crate::agents::model_catalog::TaskSpeed::Fast
            && (config
                .get("features")
                .is_some_and(|f| f["fast_mode"] == false)
                || !speeds.fast_models.contains(&model))
        {
            return Err(invalid(
                "Fast mode is unavailable for the selected model".into(),
            ));
        }
    }
    let offered: Vec<&str> = selected["supportedReasoningEfforts"]
        .as_array()
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option["reasoningEffort"].as_str())
                .collect()
        })
        .unwrap_or_default();
    let reasoning_effort = match (choice.effort.clone(), configured_effort) {
        (Some(effort), _) => {
            // A catalog entry that lists no efforts says nothing either way.
            if !offered.is_empty() && !offered.contains(&effort.as_str()) {
                return Err(invalid(
                    "The selected reasoning effort is not offered by the model".into(),
                ));
            }
            effort
        }
        (None, Some(effort))
            if choice.model.is_none()
                || offered.is_empty()
                || offered.contains(&effort.as_str()) =>
        {
            effort
        }
        (None, _) => selected["defaultReasoningEffort"]
            .as_str()
            .map(str::to_owned)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| invalid("Codex did not identify the model's default effort".into()))?,
    };
    Ok(ModelSettings {
        model,
        reasoning_effort,
        speed: choice.speed,
    })
}

/// The first catalog entry `matches` accepts, paging through `model/list`; `None` when the
/// catalog ends (or starts repeating itself) without one.
fn find_catalog_entry<E>(
    list_models: &mut impl FnMut(Option<String>) -> Result<Value, E>,
    invalid: &impl Fn(String) -> E,
    matches: impl Fn(&Value) -> bool,
) -> Result<Option<Value>, E> {
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = list_models(cursor)?;
        let models = page["data"]
            .as_array()
            .ok_or_else(|| invalid("Codex did not return a model catalog".into()))?;
        if let Some(selected) = models.iter().find(|entry| matches(entry)) {
            return Ok(Some(selected.clone()));
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if cursor
            .as_ref()
            .is_none_or(|value| !seen.insert(value.clone()))
        {
            return Ok(None);
        }
    }
}

// ThreadStartParams uses SandboxMode (kebab-case), not turn/start's SandboxPolicy.
#[derive(serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum ThreadSandboxMode {
    DangerFullAccess,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ThreadStartParams<'a> {
    cwd: &'a str,
    ephemeral: bool,
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'static str>,
    config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_policy: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox: Option<ThreadSandboxMode>,
}

fn thread_start_params(cwd: &str, yolo: bool, settings: &ModelSettings) -> Value {
    serde_json::to_value(ThreadStartParams {
        cwd,
        ephemeral: false,
        model: &settings.model,
        service_tier: settings.speed.map(|s| s.service_tier()),
        config: json!({"model_reasoning_effort":settings.reasoning_effort}),
        approval_policy: yolo.then_some("never"),
        sandbox: yolo.then_some(ThreadSandboxMode::DangerFullAccess),
    })
    .expect("thread start parameters contain only serializable values")
}

pub fn create(
    installation: &Installation,
    cwd: &str,
    yolo: bool,
    choice: &ModelChoice,
    on_created: impl FnOnce(&str, &ModelSettings) -> Result<(), String>,
) -> Result<String, CreationError> {
    create_or_finish(
        installation,
        cwd,
        yolo,
        choice,
        None,
        None,
        on_created,
        RESPONSE_TIMEOUT,
    )
}

pub fn finish_creation(
    installation: &Installation,
    cwd: &str,
    id: &str,
    choice: &ModelChoice,
    model_settings: Option<&ModelSettings>,
    on_created: impl FnOnce(&str, &ModelSettings) -> Result<(), String>,
) -> Result<String, CreationError> {
    create_or_finish(
        installation,
        cwd,
        false,
        choice,
        Some(id),
        model_settings,
        on_created,
        RESPONSE_TIMEOUT,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_or_finish(
    installation: &Installation,
    cwd: &str,
    yolo: bool,
    choice: &ModelChoice,
    existing: Option<&str>,
    model_settings: Option<&ModelSettings>,
    on_created: impl FnOnce(&str, &ModelSettings) -> Result<(), String>,
    response_timeout: Duration,
) -> Result<String, CreationError> {
    prepare_thread(
        installation,
        cwd,
        yolo,
        choice,
        existing,
        model_settings,
        |id, settings, _| on_created(id, settings),
        ThreadPreparation::Legacy,
        response_timeout,
    )
    .map(|(id, _)| id)
}

pub(super) type OnThreadCreated<'a> =
    dyn FnMut(&str, &ModelSettings, Option<&str>) -> Result<(), String> + 'a;

pub fn create_and_materialize(
    installation: &Installation,
    cwd: &str,
    yolo: bool,
    choice: &ModelChoice,
    initial_name: &str,
    on_created: &mut OnThreadCreated<'_>,
) -> Result<(String, Option<String>), CreationError> {
    prepare_thread(
        installation,
        cwd,
        yolo,
        choice,
        None,
        None,
        on_created,
        ThreadPreparation::Queue { initial_name },
        RESPONSE_TIMEOUT,
    )
}

pub fn finish_materialize(
    installation: &Installation,
    cwd: &str,
    id: &str,
    yolo: bool,
    choice: &ModelChoice,
    model_settings: Option<&ModelSettings>,
    on_created: &mut OnThreadCreated<'_>,
) -> Result<(String, Option<String>), CreationError> {
    prepare_thread(
        installation,
        cwd,
        yolo,
        choice,
        Some(id),
        model_settings,
        on_created,
        ThreadPreparation::Queue { initial_name: "" },
        RESPONSE_TIMEOUT,
    )
}

enum ThreadPreparation<'a> {
    Legacy,
    Queue { initial_name: &'a str },
}

pub(super) fn apply_thread_settings(params: &mut Value, settings: &ModelSettings, yolo: bool) {
    params["model"] = json!(settings.model);
    params["effort"] = json!(settings.reasoning_effort);
    if let Some(speed) = settings.speed {
        params["serviceTier"] = json!(speed.service_tier());
    }
    // The collaboration mode takes precedence over top-level effort when the App starts a turn.
    params["collaborationMode"] = json!({
        "mode":"default",
        "settings":{
            "model":settings.model,
            "reasoning_effort":settings.reasoning_effort,
            "developer_instructions":null
        }
    });
    if yolo {
        params["approvalPolicy"] = json!("never");
        params["sandboxPolicy"] = json!({"type":"dangerFullAccess"});
    }
}

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

#[allow(clippy::too_many_arguments)]
fn prepare_thread(
    installation: &Installation,
    cwd: &str,
    yolo: bool,
    choice: &ModelChoice,
    existing: Option<&str>,
    model_settings: Option<&ModelSettings>,
    on_created: impl FnOnce(&str, &ModelSettings, Option<&str>) -> Result<(), String>,
    preparation: ThreadPreparation<'_>,
    response_timeout: Duration,
) -> Result<(String, Option<String>), CreationError> {
    let mut session_id = existing.map(str::to_owned);
    let mut start_attempted = false;
    run_app_server(installation, Some(cwd), response_timeout, |server| {
        let settings = match model_settings {
            Some(settings) => settings.clone(),
            None => {
                let config =
                    server.request("config/read", json!({"cwd":cwd,"includeLayers":false}))?;
                resolve_model_settings(
                    &config,
                    choice,
                    |cursor| {
                        server.request(
                            "model/list",
                            json!({"includeHidden":true,"limit":100,"cursor":cursor}),
                        )
                    },
                    |message| RpcError::new("model-settings", None, message),
                )?
            }
        };
        let mut path = None;
        if existing.is_none() {
            start_attempted = true;
            let result =
                server.request("thread/start", thread_start_params(cwd, yolo, &settings))?;
            let id = result["thread"]["id"]
                .as_str()
                .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                .ok_or_else(|| {
                    RpcError::new(
                        "thread-id",
                        Some("thread/start"),
                        "No valid thread ID returned",
                    )
                })?;
            session_id = Some(id.to_owned());
            path = result["thread"]["path"]
                .as_str()
                .filter(|path| !path.is_empty())
                .map(str::to_owned);
        }
        let id = session_id
            .as_deref()
            .expect("created or existing thread ID");
        if existing.is_none() || model_settings.is_none() {
            on_created(id, &settings, path.as_deref())
                .map_err(|e| RpcError::new("persist-thread", None, e))?;
        }
        match preparation {
            ThreadPreparation::Legacy => {
                // Leave the thread unnamed so the App can generate its first-turn title.
                server.request("thread/read", json!({"threadId":id,"includeTurns":false}))?;
            }
            ThreadPreparation::Queue { initial_name } => {
                if existing.is_none() {
                    // Naming makes the empty thread available to an independent server.
                    server.request(
                        "thread/name/set",
                        json!({"threadId":id,"name":initial_name}),
                    )?;
                } else {
                    // A fresh creator must load the saved thread before updating its settings.
                    let resumed = server.request("thread/resume", json!({"threadId":id}))?;
                    path = resumed["thread"]["path"]
                        .as_str()
                        .filter(|path| !path.is_empty())
                        .map(str::to_owned);
                }
                let mut params = json!({"threadId":id});
                apply_thread_settings(&mut params, &settings, yolo);
                server.request("thread/settings/update", params)?;
            }
        }
        Ok((id.to_owned(), path))
    })
    .map_err(|error| {
        let outcome = if error.stage == "persist-thread" {
            CreationOutcome::Unknown
        } else if session_id.is_some() {
            CreationOutcome::Created
        } else if !start_attempted
            || (error.method == Some("thread/start") && error.invalid_request())
        {
            CreationOutcome::Rejected
        } else {
            CreationOutcome::Unknown
        };
        CreationError {
            message: error.message,
            stage: error.stage.into(),
            method: error.method.map(str::to_owned),
            code: error.code,
            session_id,
            outcome,
        }
    })
}

const ENQUEUE_REJECTED: &str = "Codex queue rejected before submission: ";

pub(super) fn enqueue_rejected(error: &str) -> bool {
    error.starts_with(ENQUEUE_REJECTED)
}

pub fn enqueue_message(
    installation: &Installation,
    thread_id: &str,
    client_id: &str,
    input: &[Value],
) -> Result<String, String> {
    const ADD: &str = "thread/queue/add";
    let mut attempted = false;
    run_app_server(installation, None, RESPONSE_TIMEOUT, |server| {
        attempted = true;
        let result = server.request(
            ADD,
            json!({"threadId":thread_id,"clientUserMessageId":client_id,"input":input}),
        )?;
        result["queuedSubmission"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| RpcError::new("response", Some(ADD), "Missing queued submission ID"))
    })
    .map_err(|error| {
        if !attempted || error.method == Some(ADD) && error.invalid_request() {
            format!("{ENQUEUE_REJECTED}{}", error.message)
        } else {
            format!(
                "Codex queue submission outcome is unknown: {}",
                error.message
            )
        }
    })
}

/// How naming an existing thread ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRename {
    Renamed,
    /// Codex has no saved thread with this ID.
    UnknownThread,
}

const RENAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Name an existing thread through an independent app-server (`thread/name/set`). Codex saves the
/// name with the thread (`threads.name` and the session index), where the App reads it the next
/// time it lists or reads the thread; a thread the App holds open is not told about it. The
/// server is not kept: it exits as soon as the call is answered.
pub fn rename_thread(
    installation: &Installation,
    thread_id: &str,
    name: &str,
) -> Result<ThreadRename, String> {
    const SET: &str = "thread/name/set";
    run_app_server(installation, None, RENAME_TIMEOUT, |server| {
        server.request(SET, json!({"threadId": thread_id, "name": name}))
    })
    .map(|_| ThreadRename::Renamed)
    .or_else(|error| {
        if error.method == Some(SET) && error.invalid_request() {
            Ok(ThreadRename::UnknownThread)
        } else {
            Err(error.message)
        }
    })
}

struct RpcError {
    message: String,
    stage: &'static str,
    method: Option<&'static str>,
    code: Option<i64>,
}

impl RpcError {
    fn new(stage: &'static str, method: Option<&'static str>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            stage,
            method,
            code: None,
        }
    }

    fn invalid_request(&self) -> bool {
        matches!(self.code, Some(-32600 | -32602))
    }
}

struct AppServer {
    stdin: ChildStdin,
    responses: mpsc::Receiver<Value>,
    counter: u64,
    response_timeout: Duration,
}

impl AppServer {
    fn request(&mut self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.counter += 1;
        self.write(
            json!({"id":self.counter,"method":method,"params":params}),
            method,
        )?;
        let deadline = Instant::now() + self.response_timeout;
        loop {
            let response = self
                .responses
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| {
                    RpcError::new(
                        "response",
                        Some(method),
                        "Thread creation response unavailable",
                    )
                })?;
            if response["id"].as_u64() != Some(self.counter) {
                continue;
            }
            if let Some(error) = response.get("error") {
                let mut failure = RpcError::new(
                    "response",
                    Some(method),
                    error["message"]
                        .as_str()
                        .unwrap_or("Thread creation rejected"),
                );
                failure.code = error["code"].as_i64();
                return Err(failure);
            }
            return response.get("result").cloned().ok_or_else(|| {
                RpcError::new("response", Some(method), "Invalid creation response")
            });
        }
    }

    fn write(&mut self, value: Value, method: &'static str) -> Result<(), RpcError> {
        writeln!(self.stdin, "{value}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| RpcError::new("write", Some(method), e.to_string()))
    }
}

fn run_app_server<T>(
    installation: &Installation,
    cwd: Option<&str>,
    response_timeout: Duration,
    run: impl FnOnce(&mut AppServer) -> Result<T, RpcError>,
) -> Result<T, RpcError> {
    let mut command = Command::new(&installation.executable);
    command
        .args(["app-server", "--listen", "stdio://"])
        .env("CODEX_HOME", &installation.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|e| RpcError::new("spawn", None, e.to_string()))?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, responses) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                if tx.send(value).is_err() {
                    break;
                }
            }
        }
    });
    let mut server = AppServer {
        stdin,
        responses,
        counter: 0,
        response_timeout,
    };
    let result = (|| {
        server.request(
            "initialize",
            json!({"clientInfo":{"name":"askhuman","title":"AskHuman","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
        )?;
        server.write(json!({"method":"initialized"}), "initialized")?;
        run(&mut server)
    })();
    drop(server);
    let exited = wait_for_app_server(&mut child);
    let _ = reader.join();
    if result.is_ok() && !exited {
        return Err(RpcError::new(
            "runtime-exit",
            None,
            "Creation runtime did not exit cleanly",
        ));
    }
    result
}

fn wait_for_app_server(child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        pub(in crate::codex_desktop) static PLIST_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        pub(in crate::codex_desktop) static DB_OPENS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    const VERSION_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleShortVersionString</key>

    <string>
        26.1120.50957
    </string>
</dict></plist>"#;

    #[test]
    fn bundle_version_reads_xml_with_whitespace_and_tolerates_missing_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let plist = dir.path().join("Info.plist");
        assert_eq!(bundle_version(&plist), None);
        std::fs::write(&plist, VERSION_PLIST).unwrap();
        assert_eq!(bundle_version(&plist), Some((26, 1120, 50957)));
        std::fs::write(
            &plist,
            VERSION_PLIST.replace("ShortVersionString", "Version"),
        )
        .unwrap();
        assert_eq!(bundle_version(&plist), None);
        std::fs::write(
            &plist,
            VERSION_PLIST.replace("<string>", "<key>Other</key><string>"),
        )
        .unwrap();
        assert_eq!(bundle_version(&plist), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn bundle_version_reads_binary_plist() {
        let dir = tempfile::tempdir().unwrap();
        let plist = dir.path().join("Info.plist");
        std::fs::write(&plist, VERSION_PLIST).unwrap();
        assert!(Command::new("/usr/bin/plutil")
            .args(["-convert", "binary1"])
            .arg(&plist)
            .status()
            .unwrap()
            .success());
        assert_eq!(bundle_version(&plist), Some((26, 1120, 50957)));
    }

    #[test]
    fn bundle_version_comparison_uses_numeric_components() {
        for (version, removed) in [
            ("26.1111.21308", false),
            ("26.1117.31557", false),
            ("26.1117.31558", true),
            ("26.1120.50957", true),
            ("26.1201.41126", true),
        ] {
            assert_eq!(
                parse_version(version).unwrap() >= IPC_REMOVED_MIN_VERSION,
                removed
            );
        }
        assert_eq!(parse_version("26.1117"), Some((26, 1117, 0)));
        assert_eq!(parse_version("26.1117.31558.1"), Some((26, 1117, 31558)));
        assert_eq!(parse_version("26.1117.31558.beta"), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn control_requires_legacy_ipc_or_a_live_socket_but_open_only_needs_installation() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let app = dir.path().join("ChatGPT.app");
        let home = dir.path().join("codex");
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        std::fs::write(app.join("Contents/Resources/codex"), "test runtime").unwrap();
        std::fs::create_dir_all(home.join("ipc")).unwrap();
        let config = Config {
            app_path: app.to_string_lossy().into_owned(),
            codex_home: home.to_string_lossy().into_owned(),
            ..Config::default()
        };
        let plist = app.join("Contents/Info.plist");
        assert!(inspect_for_control(&config).is_ok());
        std::fs::write(
            &plist,
            VERSION_PLIST.replace("26.1120.50957", "26.1111.21308"),
        )
        .unwrap();
        assert!(inspect_for_control(&config).is_ok());
        std::fs::write(&plist, VERSION_PLIST).unwrap();

        let socket = inspect(&config).unwrap().socket;
        assert_eq!(
            inspect_for_control(&config).err(),
            Some(UnavailableReason::AppIpcUnavailable)
        );
        // Bind and close a stale socket in a child process so concurrent test spawns
        // cannot hold the listener fd open across drop().
        assert!(Command::new("python3")
            .args([
                "-c",
                "import socket, sys; s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.close()",
            ])
            .arg(&socket)
            .status()
            .unwrap()
            .success());
        assert!(socket.exists());
        assert_eq!(
            inspect_for_control(&config).err(),
            Some(UnavailableReason::AppIpcUnavailable)
        );
        std::fs::remove_file(&socket).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let control = inspect_control(&config).unwrap();
        assert_eq!(control.installation.socket, socket);
        assert_eq!(control.transport, CreateTransport::LegacyIpc);
        drop(listener);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn control_uses_queue_at_the_bundle_cutoff_and_caches_the_bundled_cli_probe() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("ChatGPT.app");
        let executable = app.join("Contents/Resources/codex");
        let probes = dir.path().join("probes");
        let config = Config {
            app_path: app.to_string_lossy().into_owned(),
            codex_home: dir.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        let write_version = |version| {
            std::fs::write(&executable, format!(
                "#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho probe >> '{}'\necho 'codex-cli {version}'\n",
                probes.display()
            )).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        write_version("0.171.0-alpha.13.2");
        let transport = || inspect_control(&config).map(|control| control.transport);
        let plist = app.join("Contents/Info.plist");
        assert_eq!(transport(), Ok(CreateTransport::LegacyIpc));
        std::fs::write(
            &plist,
            VERSION_PLIST.replace("26.1120.50957", "26.1117.31557"),
        )
        .unwrap();
        assert_eq!(transport(), Ok(CreateTransport::LegacyIpc));
        assert!(!probes.exists());
        std::fs::write(
            &plist,
            VERSION_PLIST.replace("26.1120.50957", "26.1117.31558"),
        )
        .unwrap();
        for _ in 0..3 {
            assert_eq!(transport(), Ok(CreateTransport::Queue));
        }
        assert_eq!(std::fs::read_to_string(&probes).unwrap(), "probe\n");
        write_version("0.147.9");
        assert_eq!(transport(), Err(UnavailableReason::AppIpcUnavailable));
        write_version("0.148.0-rc.1");
        assert_eq!(transport(), Ok(CreateTransport::Queue));
        assert_eq!(
            std::fs::read_to_string(&probes).unwrap(),
            "probe\nprobe\nprobe\n"
        );
    }

    #[test]
    fn initial_title_prefers_the_first_nonempty_line_and_caps_unicode_characters() {
        let files = ["/tmp/截图.png".into(), "/tmp/other.txt".into()];
        assert_eq!(
            initial_title(" \n  First line  \r\n second line", &files),
            "First line"
        );
        assert_eq!(initial_title(&"界".repeat(81), &files), "界".repeat(80));
        assert_eq!(initial_title(" \r\n\t", &files), "截图.png");
        assert_eq!(initial_title("", &[]), "New task");
    }

    #[test]
    fn desktop_thread_lookup_matches_list_eligibility_and_reads_the_rollout_path() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("state_5.sqlite")).unwrap();
        conn.execute_batch("CREATE TABLE threads (id TEXT, archived INTEGER, originator TEXT, source TEXT, rollout_path TEXT);").unwrap();
        for (id, archived, originator, source, desktop) in [
            ("desktop", 0, Some("Codex Desktop"), "vscode", true),
            ("work", 0, Some("codex_work_desktop"), "vscode", true),
            ("mobile", 0, Some("codex_mobile_bridge"), "vscode", true),
            ("created", 0, Some("askhuman"), "appServer", true),
            ("older", 0, None, "vscode", true),
            ("cli", 0, Some("codex_cli_rs"), "vscode", false),
            ("archived", 1, Some("Codex Desktop"), "vscode", false),
            ("subagent", 0, Some("askhuman"), "{\"subagent\":{}}", false),
        ] {
            conn.execute(
                "INSERT INTO threads VALUES (?1,?2,?3,?4,'/tmp/rollout.jsonl')",
                rusqlite::params![id, archived, originator, source],
            )
            .unwrap();
            assert_eq!(is_desktop_thread(dir.path(), id), desktop, "{id}");
        }
        assert_eq!(
            desktop_threads(
                dir.path(),
                &["work", "older", "cli", "archived", "subagent", "missing"]
            )
            .unwrap(),
            HashSet::from(["work".to_owned(), "older".to_owned()]),
        );
        assert!(!is_desktop_thread(dir.path(), "missing"));
        assert_eq!(
            thread_rollout_path(dir.path(), "created").as_deref(),
            Some(Path::new("/tmp/rollout.jsonl"))
        );
        assert_eq!(thread_rollout_path(dir.path(), "missing"), None);
    }

    #[test]
    fn queue_and_rollout_correlate_the_exact_client_message() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(
            find_queued_submission(home, "thread", "client").unwrap(),
            None
        );
        let conn = rusqlite::Connection::open(home.join("queue_1.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE queued_items (id TEXT, thread_id TEXT, payload_json TEXT);",
        )
        .unwrap();
        for (id, thread, client) in [
            ("other-thread", "other", "client"),
            ("other-client", "thread", "other"),
            ("submission", "thread", "client"),
        ] {
            let payload = json!({"UserInput":{"content":[],"client_id":client}});
            conn.execute(
                "INSERT INTO queued_items VALUES (?1,?2,?3)",
                [id, thread, &payload.to_string()],
            )
            .unwrap();
        }
        assert_eq!(
            find_queued_submission(home, "thread", "client")
                .unwrap()
                .as_deref(),
            Some("submission")
        );
        assert_eq!(
            find_queued_submission(home, "thread", "missing").unwrap(),
            None
        );
        conn.execute_batch("DROP TABLE queued_items;").unwrap();
        assert!(find_queued_submission(home, "thread", "client").is_err());

        let rollout = home.join("rollout.jsonl");
        std::fs::write(&rollout, concat!(
            "{\"type\":\"response_item\",\"payload\":{\"type\":\"user_message\",\"client_id\":\"response-only\"}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"client_id\":\"agent-only\"}}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"client_id\":\"client\"}}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"client_id\":\"compat-client\"}}\n",
            "{\"partial\":"
        )).unwrap();
        assert!(rollout_has_client_message(&rollout, "client"));
        assert!(rollout_has_client_message(&rollout, "compat-client"));
        for not_user in ["missing", "response-only", "agent-only"] {
            assert!(!rollout_has_client_message(&rollout, not_user));
        }
    }

    fn settings() -> ModelSettings {
        ModelSettings {
            speed: None,
            model: "configured-model".into(),
            reasoning_effort: "max".into(),
        }
    }

    #[test]
    fn thread_start_matches_the_bundled_runtime_schema() {
        let schema: Value =
            serde_json::from_str(include_str!("fixtures/thread-start-contract.json")).unwrap();
        let model_schema: Value =
            serde_json::from_str(include_str!("fixtures/model-settings-contract.json")).unwrap();
        let default = thread_start_params("/project", false, &settings());
        assert_eq!(
            default,
            json!({"cwd":"/project","ephemeral":false,"model":"configured-model","config":{"model_reasoning_effort":"max"}})
        );
        let yolo = thread_start_params("/project", true, &settings());
        for field in yolo.as_object().unwrap().keys() {
            assert!(
                schema["properties"].get(field).is_some()
                    || model_schema["threadStartProperties"].get(field).is_some(),
                "unknown field: {field}"
            );
        }
        assert!(schema["definitions"]["SandboxMode"]["enum"]
            .as_array()
            .unwrap()
            .contains(&yolo["sandbox"]));
        assert!(schema["definitions"]["AskForApproval"]["oneOf"][0]["enum"]
            .as_array()
            .unwrap()
            .contains(&yolo["approvalPolicy"]));
    }

    #[test]
    fn configured_model_and_effort_take_priority_over_model_catalog_defaults() {
        let resolved = resolve_model_settings(
            &json!({"config":{"model":"configured-model","model_reasoning_effort":"max"}}),
            &ModelChoice::default(),
            |_| -> Result<Value, String> {
                panic!("explicit defaults do not need the model catalog")
            },
            |message| message,
        )
        .unwrap();
        assert_eq!(resolved, settings());
    }

    #[test]
    fn unset_defaults_resolve_the_selected_model_across_catalog_pages() {
        for (model, effort, expected) in [
            (Some("configured-model"), None, "medium"),
            (None, Some("high"), "high"),
            (None, None, "medium"),
        ] {
            let mut cursors = Vec::new();
            let resolved = resolve_model_settings(
                &json!({"config":{"model":model,"model_reasoning_effort":effort}}),
                &ModelChoice::default(),
                |cursor| -> Result<Value, String> {
                    cursors.push(cursor.clone());
                    Ok(if cursor.is_none() {
                        json!({"data":[{"model":"other-model","isDefault":false,"defaultReasoningEffort":"low"}],"nextCursor":"page-2"})
                    } else {
                        json!({"data":[{"model":"configured-model","isDefault":true,"defaultReasoningEffort":"medium"}],"nextCursor":null})
                    })
                },
                |message| message,
            ).unwrap();
            assert_eq!(resolved.model, "configured-model");
            assert_eq!(resolved.reasoning_effort, expected);
            assert_eq!(cursors, [None, Some("page-2".into())]);
        }
    }

    #[test]
    fn missing_or_malformed_launch_defaults_fail_without_silently_changing_models() {
        for config in [
            json!({}),
            json!({"config":{"model":12}}),
            json!({"config":{"model":"missing-model"}}),
        ] {
            assert!(resolve_model_settings(
                &config,
                &ModelChoice::default(),
                |_| Ok(json!({"data":[],"nextCursor":null})),
                |message| message
            )
            .is_err());
        }
        let mut calls = 0;
        assert!(resolve_model_settings(
            &json!({"config":{}}),
            &ModelChoice::default(),
            |_| {
                calls += 1;
                Ok(json!({"data":[],"nextCursor":"same-page"}))
            },
            |message| message
        )
        .is_err());
        assert_eq!(calls, 2);
    }

    /// `model/list` entries shaped like the app-server schema; `efforts` are the offered ones.
    fn entry(model: &str, is_default: bool, efforts: &[&str], default_effort: &str) -> Value {
        json!({
            "id": format!("id-of-{model}"),
            "model": model,
            "isDefault": is_default,
            "defaultReasoningEffort": default_effort,
            "supportedReasoningEfforts": efforts
                .iter()
                .map(|effort| json!({"reasoningEffort": effort, "description": ""}))
                .collect::<Vec<_>>(),
        })
    }

    fn pick(model: Option<&str>, effort: Option<&str>) -> ModelChoice {
        ModelChoice::new(model.map(str::to_string), effort.map(str::to_string))
    }

    /// Resolves against a two-page catalog and returns the outcome with the cursors asked for.
    fn resolve_in_catalog(
        config: Value,
        choice: &ModelChoice,
    ) -> (Result<ModelSettings, String>, Vec<Option<String>>) {
        let mut cursors = Vec::new();
        let resolved = resolve_model_settings(
            &config,
            choice,
            |cursor| -> Result<Value, String> {
                cursors.push(cursor.clone());
                Ok(if cursor.is_none() {
                    json!({"data":[
                        entry("model-a", true, &["low", "medium", "high"], "medium"),
                    ],"nextCursor":"page-2"})
                } else {
                    json!({"data":[
                        entry("model-b", false, &["medium", "high", "xhigh"], "high"),
                        entry("model-c", false, &[], "low"),
                    ],"nextCursor":null})
                })
            },
            |message| message,
        );
        (resolved, cursors)
    }

    fn settings_of(model: &str, effort: &str) -> ModelSettings {
        ModelSettings {
            speed: None,
            model: model.into(),
            reasoning_effort: effort.into(),
        }
    }

    #[test]
    fn a_picked_model_is_looked_up_and_takes_the_configured_effort_only_when_it_offers_it() {
        let configured = |effort: Option<&str>| json!({"config":{"model":"model-a","model_reasoning_effort":effort}});

        // The model on page 2 offers the configured effort: keep it.
        let (resolved, cursors) =
            resolve_in_catalog(configured(Some("high")), &pick(Some("model-b"), None));
        assert_eq!(resolved.unwrap(), settings_of("model-b", "high"));
        assert_eq!(cursors, [None, Some("page-2".into())]);

        // It does not offer it: that model's own default instead of a thread that cannot start.
        let (resolved, _) =
            resolve_in_catalog(configured(Some("low")), &pick(Some("model-b"), None));
        assert_eq!(resolved.unwrap(), settings_of("model-b", "high"));

        // Nothing configured: the model's default.
        let (resolved, _) = resolve_in_catalog(configured(None), &pick(Some("model-a"), None));
        assert_eq!(resolved.unwrap(), settings_of("model-a", "medium"));

        // A model that lists no efforts leaves the configured one alone.
        let (resolved, _) =
            resolve_in_catalog(configured(Some("max")), &pick(Some("model-c"), None));
        assert_eq!(resolved.unwrap(), settings_of("model-c", "max"));

        // Matched by `id` as well as by `model`; the thread gets the model name.
        let (resolved, _) =
            resolve_in_catalog(configured(Some("high")), &pick(Some("id-of-model-b"), None));
        assert_eq!(resolved.unwrap(), settings_of("id-of-model-b", "high"));

        // No model configured at all: the picked one still resolves.
        let (resolved, _) = resolve_in_catalog(json!({"config":{}}), &pick(Some("model-b"), None));
        assert_eq!(resolved.unwrap(), settings_of("model-b", "high"));
    }

    #[test]
    fn a_picked_effort_must_be_offered_by_the_model_it_goes_with() {
        let config = || json!({"config":{"model":"model-a","model_reasoning_effort":"low"}});

        // Both picked.
        let (resolved, _) = resolve_in_catalog(config(), &pick(Some("model-b"), Some("xhigh")));
        assert_eq!(resolved.unwrap(), settings_of("model-b", "xhigh"));
        let (resolved, _) = resolve_in_catalog(config(), &pick(Some("model-b"), Some("low")));
        assert!(resolved.unwrap_err().contains("not offered"));

        // Only the effort: it goes with the configured model, even when both are configured.
        let (resolved, cursors) = resolve_in_catalog(config(), &pick(None, Some("high")));
        assert_eq!(resolved.unwrap(), settings_of("model-a", "high"));
        assert_eq!(cursors, [None]);
        let (resolved, _) = resolve_in_catalog(config(), &pick(None, Some("xhigh")));
        assert!(resolved.unwrap_err().contains("not offered"));

        // Only the effort, with the model left to Codex's default.
        let (resolved, _) = resolve_in_catalog(json!({"config":{}}), &pick(None, Some("high")));
        assert_eq!(resolved.unwrap(), settings_of("model-a", "high"));

        // A model without declared efforts accepts the pick as it is.
        let (resolved, _) = resolve_in_catalog(config(), &pick(Some("model-c"), Some("anything")));
        assert_eq!(resolved.unwrap(), settings_of("model-c", "anything"));
    }

    #[test]
    fn a_model_the_catalog_does_not_offer_is_an_error_not_a_silent_fallback() {
        let (resolved, cursors) = resolve_in_catalog(
            json!({"config":{"model":"model-a","model_reasoning_effort":"low"}}),
            &pick(Some("gone"), Some("low")),
        );
        assert!(resolved.unwrap_err().contains("selected model"));
        assert_eq!(cursors, [None, Some("page-2".into())]);

        // A catalog that repeats a cursor ends the search instead of looping.
        let mut calls = 0;
        assert!(resolve_model_settings(
            &json!({"config":{}}),
            &pick(Some("gone"), None),
            |_| {
                calls += 1;
                Ok::<_, String>(json!({"data":[],"nextCursor":"same-page"}))
            },
            |message| message
        )
        .is_err());
        assert_eq!(calls, 2);
    }

    #[cfg(unix)]
    pub(in crate::codex_desktop) fn fake_runtime(fault: &str) -> (tempfile::TempDir, Installation) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("app-server");
        let trace = dir.path().join("trace.jsonl");
        let script = format!(
            "#!/usr/bin/env python3\nFAULT={fault:?}\nTRACE={:?}\n",
            trace.to_string_lossy()
        );
        std::fs::write(&executable, script + r#"
import json, os, sqlite3, sys
assert sys.argv[1:] == ['app-server', '--listen', 'stdio://']
for line in sys.stdin:
    req = json.loads(line)
    with open(TRACE, 'a') as f:
        f.write(json.dumps(dict(req, pid=os.getpid(), cwd=os.getcwd(), home=os.environ['CODEX_HOME'])) + '\n')
    method = req['method']
    if method == 'initialized':
        continue
    if (method == 'thread/start' and FAULT == 'start-drop') or (method == 'thread/queue/add' and FAULT == 'queue-drop'):
        sys.exit(0)
    if method == 'thread/queue/add' and FAULT == 'queue-write-drop':
        db = sqlite3.connect(os.path.join(os.environ['CODEX_HOME'], 'queue_1.sqlite'))
        db.execute('CREATE TABLE IF NOT EXISTS queued_items (id TEXT, thread_id TEXT, payload_json TEXT)')
        args = req['params']
        payload = {'UserInput': {'content': args['input'], 'client_id': args['clientUserMessageId']}}
        db.execute('INSERT INTO queued_items VALUES (?, ?, ?)', ('queued-item', args['threadId'], json.dumps(payload)))
        db.commit()
        sys.exit(0)
    if method == 'thread/start' and FAULT == 'start-timeout':
        continue
    rejected = (method == 'initialize' and FAULT == 'initialize-reject') or (method == 'config/read' and FAULT == 'config-reject') or (method == 'thread/start' and FAULT in ['start-reject', 'start-other']) or (method == 'thread/read' and (FAULT == 'read-reject' or (FAULT == 'history-unsupported' and req['params'].get('includeTurns')))) or (method == 'thread/queue/add' and FAULT == 'queue-reject') or (method == 'thread/name/set' and FAULT in ['name-unknown', 'name-other'])
    if rejected:
        resp = {'id':req['id'], 'error':{'code':-32000 if FAULT in ['start-other', 'name-other'] else -32602, 'message':'injected rejection'}}
    elif method == 'config/read':
        resp = {'id': req['id'], 'result': {'config': {'model': 'configured-model', 'model_reasoning_effort': 'max'}}}
    elif method == 'model/list':
        resp = {'id': req['id'], 'result': {'data': [{'id': 'model-x', 'model': 'model-x', 'isDefault': False, 'defaultReasoningEffort': 'medium', 'additionalSpeedTiers': ['fast'], 'supportedReasoningEfforts': [{'reasoningEffort': 'low', 'description': ''}, {'reasoningEffort': 'medium', 'description': ''}]}], 'nextCursor': None}}
    elif method == 'thread/queue/add':
        resp = {'id': req['id'], 'result': {'queuedSubmission': {'id': 'queued-item'}}}
    else:
        resp = {'id':req['id'], 'result':{'thread':{'id':'10000000-0000-4000-8000-000000000001', 'path':os.path.join(os.environ['CODEX_HOME'], 'rollout.jsonl')}}}
    print(json.dumps(resp), flush=True)
sys.exit(1 if FAULT == 'exit' else 0)
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let installation = Installation {
            app: dir.path().into(),
            executable,
            home: dir.path().into(),
            socket: dir.path().join("unused"),
        };
        (dir, installation)
    }

    #[cfg(unix)]
    pub(in crate::codex_desktop) fn trace(dir: &tempfile::TempDir) -> Vec<Value> {
        std::fs::read_to_string(dir.path().join("trace.jsonl"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }

    #[test]
    #[cfg(unix)]
    fn renaming_a_thread_is_one_call_to_an_independent_app_server() {
        let (dir, installation) = fake_runtime("success");
        let thread = "20000000-0000-4000-8000-000000000002";
        assert_eq!(
            rename_thread(&installation, thread, "Fix the login redirect"),
            Ok(ThreadRename::Renamed)
        );
        let calls = trace(&dir);
        assert_eq!(
            calls
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["initialize", "initialized", "thread/name/set"],
            "the thread is neither started nor resumed: only its name changes"
        );
        assert_eq!(
            calls[2]["params"],
            json!({"threadId": thread, "name": "Fix the login redirect"})
        );
        assert_eq!(calls[0]["params"]["clientInfo"]["name"], "askhuman");
    }

    #[test]
    #[cfg(unix)]
    fn a_thread_codex_does_not_know_is_reported_apart_from_a_failure() {
        let thread = "20000000-0000-4000-8000-000000000002";
        let (_dir, installation) = fake_runtime("name-unknown");
        assert_eq!(
            rename_thread(&installation, thread, "Anything"),
            Ok(ThreadRename::UnknownThread)
        );
        let (_dir, installation) = fake_runtime("name-other");
        assert_eq!(
            rename_thread(&installation, thread, "Anything"),
            Err("injected rejection".to_string())
        );
        let (_dir, installation) = fake_runtime("initialize-reject");
        assert!(rename_thread(&installation, thread, "Anything").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn queue_creator_materializes_once_and_enqueuer_starts_unloaded() {
        use crate::agents::model_catalog::TaskSpeed;
        for yolo in [false, true] {
            let (dir, installation) = fake_runtime("success");
            let cwd = dir.path().to_str().unwrap();
            let choice = if yolo {
                ModelChoice {
                    speed: Some(TaskSpeed::Fast),
                    ..pick(Some("model-x"), Some("low"))
                }
            } else {
                ModelChoice::default()
            };
            let mut saved = None;
            let (id, path) = create_and_materialize(
                &installation,
                cwd,
                yolo,
                &choice,
                "Initial title",
                &mut |id, settings, path| {
                    saved = Some((id.to_owned(), settings.clone(), path.map(str::to_owned)));
                    Ok(())
                },
            )
            .unwrap();
            let (saved_id, settings, saved_path) = saved.unwrap();
            assert_eq!(saved_id, id);
            assert_eq!(path, saved_path);
            assert_eq!(
                path.as_deref(),
                Some(dir.path().join("rollout.jsonl").to_str().unwrap())
            );

            let calls = trace(&dir);
            let mut expected = vec!["initialize", "initialized", "config/read"];
            if yolo {
                expected.push("model/list");
            }
            expected.extend(["thread/start", "thread/name/set", "thread/settings/update"]);
            assert_eq!(
                calls
                    .iter()
                    .map(|v| v["method"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(calls[0]["params"]["capabilities"]["experimentalApi"], true);
            assert_eq!(calls[0]["params"]["clientInfo"]["name"], "askhuman");
            assert_eq!(
                std::fs::canonicalize(calls[0]["cwd"].as_str().unwrap()).unwrap(),
                dir.path().canonicalize().unwrap()
            );
            assert_eq!(calls[0]["home"], cwd);
            assert_eq!(
                calls[calls.len() - 2]["params"],
                json!({"threadId":id,"name":"Initial title"})
            );

            let mut expected_settings = json!({
                "threadId":id, "model":settings.model, "effort":settings.reasoning_effort,
                "collaborationMode":{"mode":"default","settings":{
                    "model":settings.model,"reasoning_effort":settings.reasoning_effort,"developer_instructions":null
                }}
            });
            if yolo {
                expected_settings["serviceTier"] = json!(TaskSpeed::Fast.service_tier());
                expected_settings["approvalPolicy"] = json!("never");
                expected_settings["sandboxPolicy"] = json!({"type":"dangerFullAccess"});
            }
            assert_eq!(calls.last().unwrap()["params"], expected_settings);

            assert_eq!(
                finish_materialize(
                    &installation,
                    cwd,
                    &id,
                    yolo,
                    &choice,
                    Some(&settings),
                    &mut |_, _, _| panic!("retry must reuse the saved thread and settings"),
                )
                .unwrap(),
                (id.clone(), path)
            );
            let retried = trace(&dir);
            assert_eq!(
                retried[calls.len()..]
                    .iter()
                    .map(|v| v["method"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "initialize",
                    "initialized",
                    "thread/resume",
                    "thread/settings/update"
                ]
            );

            let input = [json!({"type":"text","text":"task","text_elements":[]})];
            assert_eq!(
                enqueue_message(&installation, &id, "client", &input).unwrap(),
                "queued-item"
            );
            let enqueued = trace(&dir);
            let tail = &enqueued[retried.len()..];
            assert_eq!(
                tail.iter()
                    .map(|v| v["method"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                ["initialize", "initialized", "thread/queue/add"]
            );
            assert_ne!(tail[0]["pid"], calls[0]["pid"]);
            assert_eq!(tail[0]["home"], cwd);
            assert_eq!(tail[0]["params"]["capabilities"]["experimentalApi"], true);
            assert_eq!(
                tail[2]["params"],
                json!({"threadId":id,"clientUserMessageId":"client","input":input})
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn queue_errors_distinguish_a_rejected_request_from_a_lost_reply_or_exit_failure() {
        for (fault, rejected) in [
            ("initialize-reject", true),
            ("queue-reject", true),
            ("queue-drop", false),
            ("exit", false),
        ] {
            let (_dir, installation) = fake_runtime(fault);
            let error = enqueue_message(&installation, "thread", "client", &[]).unwrap_err();
            assert_eq!(enqueue_rejected(&error), rejected, "{fault}: {error}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn creation_helper_emits_only_empty_thread_setup_and_resume_does_not_start_again() {
        for yolo in [false, true] {
            let (dir, installation) = fake_runtime("history-unsupported");
            let mut persisted = None;
            let id = create(
                &installation,
                dir.path().to_str().unwrap(),
                yolo,
                &ModelChoice::default(),
                |id, settings| {
                    persisted = Some((id.to_string(), settings.clone()));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(persisted, Some((id.clone(), settings())));
            let calls = trace(&dir);
            let methods: Vec<_> = calls
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect();
            assert_eq!(
                methods,
                [
                    "initialize",
                    "initialized",
                    "config/read",
                    "thread/start",
                    "thread/read"
                ]
            );
            assert_eq!(
                calls[2]["params"],
                json!({"cwd":dir.path().to_str().unwrap(),"includeLayers":false})
            );
            assert_eq!(
                calls[3]["params"],
                thread_start_params(dir.path().to_str().unwrap(), yolo, &settings())
            );
            assert_eq!(
                calls[4]["params"],
                json!({"threadId":id,"includeTurns":false})
            );
            finish_creation(
                &installation,
                dir.path().to_str().unwrap(),
                &id,
                &ModelChoice::default(),
                Some(&settings()),
                |_, _| panic!("saved settings must be reused"),
            )
            .unwrap();
            assert_eq!(
                trace(&dir)
                    .iter()
                    .filter(|r| r["method"] == "thread/start")
                    .count(),
                1
            );
            assert!(!trace(&dir).iter().any(|r| r["method"] == "turn/start"));
            assert!(!trace(&dir).iter().any(|r| r["method"] == "thread/name/set"));
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_picked_model_and_effort_reach_thread_start_and_an_unknown_model_starts_nothing() {
        let (dir, installation) = fake_runtime("success");
        let cwd = dir.path().to_str().unwrap();
        let mut persisted = None;
        let id = create(
            &installation,
            cwd,
            false,
            &pick(Some("model-x"), Some("low")),
            |id, settings| {
                persisted = Some((id.to_string(), settings.clone()));
                Ok(())
            },
        )
        .unwrap();
        // The thread and the saved snapshot (which the first turn reuses) carry the same pair.
        let picked = settings_of("model-x", "low");
        assert_eq!(persisted, Some((id, picked.clone())));
        let calls = trace(&dir);
        let methods: Vec<_> = calls
            .iter()
            .map(|v| v["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "config/read",
                "model/list",
                "thread/start",
                "thread/read"
            ]
        );
        assert_eq!(
            calls[3]["params"],
            json!({"includeHidden":true,"limit":100,"cursor":null})
        );
        assert_eq!(calls[4]["params"], thread_start_params(cwd, false, &picked));

        // A model Codex does not list: rejected before `thread/start`, nothing created.
        let (dir, installation) = fake_runtime("success");
        let err = create(
            &installation,
            dir.path().to_str().unwrap(),
            false,
            &pick(Some("gone"), None),
            |_, _| panic!("no thread may be recorded"),
        )
        .unwrap_err();
        assert_eq!(err.outcome, CreationOutcome::Rejected);
        assert_eq!(err.stage, "model-settings");
        assert!(err.session_id.is_none());
        assert!(!trace(&dir).iter().any(|r| r["method"] == "thread/start"));
    }

    #[test]
    #[cfg(unix)]
    fn helper_failure_classification_retains_rpc_method_code_and_created_id() {
        for (fault, outcome, method, code, has_id) in [
            (
                "config-reject",
                CreationOutcome::Rejected,
                Some("config/read"),
                Some(-32602),
                false,
            ),
            (
                "initialize-reject",
                CreationOutcome::Rejected,
                Some("initialize"),
                Some(-32602),
                false,
            ),
            (
                "start-reject",
                CreationOutcome::Rejected,
                Some("thread/start"),
                Some(-32602),
                false,
            ),
            (
                "start-other",
                CreationOutcome::Unknown,
                Some("thread/start"),
                Some(-32000),
                false,
            ),
            (
                "start-drop",
                CreationOutcome::Unknown,
                Some("thread/start"),
                None,
                false,
            ),
            (
                "start-timeout",
                CreationOutcome::Unknown,
                Some("thread/start"),
                None,
                false,
            ),
            (
                "read-reject",
                CreationOutcome::Created,
                Some("thread/read"),
                Some(-32602),
                true,
            ),
            ("exit", CreationOutcome::Created, None, None, true),
        ] {
            let (dir, installation) = fake_runtime(fault);
            let err = create_or_finish(
                &installation,
                dir.path().to_str().unwrap(),
                true,
                &ModelChoice::default(),
                None,
                None,
                |_, _| Ok(()),
                // Process startup competes with the full parallel suite. Allow margin
                // while still exercising a bounded wait for the injected timeout.
                Duration::from_secs(5),
            )
            .unwrap_err();
            assert_eq!(err.outcome, outcome, "{fault}: {err:?}");
            assert_eq!(err.method.as_deref(), method, "{fault}: {err:?}");
            assert_eq!(err.code, code, "{fault}: {err:?}");
            assert_eq!(err.session_id.is_some(), has_id, "{fault}: {err:?}");
            assert!(!trace(&dir).iter().any(|r| r["method"] == "turn/start"));
        }
        let (dir, mut installation) = fake_runtime("success");
        let err = create(
            &installation,
            dir.path().to_str().unwrap(),
            true,
            &ModelChoice::default(),
            |_, _| Err("disk failure".into()),
        )
        .unwrap_err();
        assert_eq!(err.outcome, CreationOutcome::Unknown);
        assert_eq!(err.stage, "persist-thread");
        assert!(err.session_id.is_some());
        assert_eq!(trace(&dir).len(), 4);
        installation.executable = dir.path().join("missing-runtime");
        let err = create(
            &installation,
            dir.path().to_str().unwrap(),
            true,
            &ModelChoice::default(),
            |_, _| Ok(()),
        )
        .unwrap_err();
        assert_eq!(err.outcome, CreationOutcome::Rejected);
        assert_eq!(err.stage, "spawn");
    }

    #[test]
    #[cfg(unix)]
    fn process_faults_drive_durable_receipts_and_resume_without_duplicate_creation() {
        use super::super::actions::Action;
        for fault in [
            "config-reject",
            "start-reject",
            "start-drop",
            "read-reject",
            "exit",
        ] {
            let (dir, installation) = fake_runtime(fault);
            let path = dir.path().join("receipt.json");
            let input = json!({"op":"create","id":"operation","text":"task"});
            let mut action = Action::load(path.clone(), input.clone()).unwrap();
            action
                .ensure_thread(
                    &installation,
                    dir.path().to_str().unwrap(),
                    true,
                    &ModelChoice::default(),
                )
                .unwrap_err();
            let mut retry = Action::load(path, input).unwrap();
            if fault == "start-drop" {
                assert!(retry.receipt().is_err());
                assert_eq!(
                    trace(&dir)
                        .iter()
                        .filter(|r| r["method"] == "thread/start")
                        .count(),
                    1
                );
                continue;
            }
            assert!(retry.receipt().unwrap().is_none());
            if retry.session_id().is_some() {
                assert_eq!(retry.model_settings().unwrap(), Some(settings()));
            }
            let script = std::fs::read_to_string(&installation.executable)
                .unwrap()
                .replace(&format!("FAULT={fault:?}"), "FAULT=\"success\"")
                .replace(
                    "'model_reasoning_effort': 'max'",
                    "'model_reasoning_effort': 'high'",
                );
            std::fs::write(&installation.executable, script).unwrap();
            retry
                .ensure_thread(
                    &installation,
                    dir.path().to_str().unwrap(),
                    true,
                    &ModelChoice::default(),
                )
                .unwrap();
            let starts = trace(&dir)
                .iter()
                .filter(|r| r["method"] == "thread/start")
                .count();
            assert_eq!(
                starts,
                if fault == "start-reject" { 2 } else { 1 },
                "{fault}"
            );
            let expected_effort = if matches!(fault, "config-reject" | "start-reject") {
                "high"
            } else {
                "max"
            };
            assert_eq!(
                retry.model_settings().unwrap().unwrap().reasoning_effort,
                expected_effort,
                "{fault}"
            );
        }
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn installation_check_distinguishes_missing_app_runtime_and_data_without_a_socket() {
        let root =
            std::env::temp_dir().join(format!("askhuman-app-check-{}", uuid::Uuid::new_v4()));
        let app = root.join("Codex.app");
        let home = root.join("data");
        let config = Config {
            app_path: app.to_string_lossy().into(),
            codex_home: home.to_string_lossy().into(),
            ..Config::default()
        };
        assert_eq!(
            inspect(&config).err(),
            Some(UnavailableReason::AppNotDetected)
        );
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        assert_eq!(
            inspect(&config).err(),
            Some(UnavailableReason::AppRuntimeMissing)
        );
        std::fs::write(app.join("Contents/Resources/codex"), "test runtime").unwrap();
        assert_eq!(
            inspect(&config).err(),
            Some(UnavailableReason::AppDataUnavailable)
        );
        std::fs::create_dir_all(&home).unwrap();
        let installation = inspect(&config).unwrap();
        assert!(!installation.socket.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn discovery_excludes_terminal_archived_and_subagent_rows() {
        let home =
            std::env::temp_dir().join(format!("askhuman-discovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let db = rusqlite::Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT,title TEXT,cwd TEXT,originator TEXT,source TEXT,archived INTEGER,updated_at INTEGER); INSERT INTO threads VALUES ('app','native','/tmp','Codex Desktop','vscode',0,5),('cli','cli','/tmp','codex_cli_rs','cli',0,6),('hidden','archived','/tmp','Codex Desktop','vscode',1,7),('child','child','/tmp','Codex Desktop','subagent',0,8),('created','created','/tmp','askhuman','cli',0,9);").unwrap();
        let ids = list(&home)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["created", "app"]);
        drop(db);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn thread_title_batch_reuses_the_open_database_for_exact_lookups() {
        let home = tempfile::tempdir().unwrap();
        let config = Config {
            codex_home: home.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        let db = rusqlite::Connection::open(home.path().join("state_1.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, name TEXT, title TEXT);
             INSERT INTO threads VALUES ('a', ' Named ', 'First'), ('b', ' ', 'Second');",
        )
        .unwrap();
        let titles = config.thread_titles().unwrap();
        assert_eq!(titles.title("a").as_deref(), Some("Named"));
        assert_eq!(titles.manual_title("a").as_deref(), Some("Named"));
        assert_eq!(titles.title("b").as_deref(), Some("Second"));
        assert_eq!(titles.manual_title("b"), None);
        assert_eq!(titles.title("missing"), None);
        db.execute("UPDATE threads SET name='Changed' WHERE id='a'", [])
            .unwrap();
        assert_eq!(titles.title("a").as_deref(), Some("Changed"));
    }

    #[test]
    fn popup_titles_read_committed_renames_from_wal_for_exact_sessions() {
        let home = tempfile::tempdir().unwrap();
        let config = Config {
            codex_home: home.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        let db = rusqlite::Connection::open(home.path().join("state_5.sqlite")).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE threads(id TEXT PRIMARY KEY,name TEXT,title TEXT,cwd TEXT,originator TEXT,source TEXT,archived INTEGER,updated_at INTEGER); INSERT INTO threads VALUES ('older','Old name','Original prompt','/tmp','Codex Desktop','vscode',0,0);").unwrap();
        for i in 1..=25 {
            db.execute("INSERT INTO threads VALUES (?1,NULL,'Recent','/tmp','Codex Desktop','vscode',0,?2)", rusqlite::params![format!("newer-{i}"), i]).unwrap();
        }
        assert!(!list(home.path()).unwrap().iter().any(|r| r.id == "older"));
        assert_eq!(session_title(&config, "older").as_deref(), Some("Old name"));
        db.execute("UPDATE threads SET name='Renamed' WHERE id='older'", [])
            .unwrap();
        assert_eq!(session_title(&config, "older").as_deref(), Some("Renamed"));
        assert_eq!(session_title(&config, "older' OR 1=1 --"), None);
        db.execute("UPDATE threads SET name='  ' WHERE id='older'", [])
            .unwrap();
        assert_eq!(
            session_title(&config, "older").as_deref(),
            Some("Original prompt")
        );
    }

    #[test]
    fn popup_titles_support_old_schemas_and_unavailable_metadata() {
        let home = tempfile::tempdir().unwrap();
        let config = Config {
            codex_home: home.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        assert_eq!(session_title(&config, "session"), None);
        assert!(!home.path().join("state_5.sqlite").exists());
        let db = rusqlite::Connection::open(home.path().join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT PRIMARY KEY,title TEXT); INSERT INTO threads VALUES ('session','Legacy name');").unwrap();
        assert_eq!(
            session_title(&config, "session").as_deref(),
            Some("Legacy name")
        );
        db.execute("UPDATE threads SET title=NULL", []).unwrap();
        assert_eq!(session_title(&config, "session"), None);
        db.execute_batch("DROP TABLE threads;").unwrap();
        assert_eq!(session_title(&config, "session"), None);
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agents::model_catalog::TaskSpeed;

    #[test]
    fn explicit_speed_overrides_config_without_changing_model_or_effort() {
        for speed in [TaskSpeed::Standard, TaskSpeed::Fast] {
            let pick = ModelChoice {
                speed: Some(speed),
                model: Some("a".into()),
                effort: None,
            };
            let resolved = resolve_model_settings(&json!({"config":{"model":"a","model_reasoning_effort":"high","service_tier":"fast"}}), &pick,
                |_| Ok::<_, String>(json!({"data":[{"id":"a","model":"a","serviceTiers":[{"id":"fast"}],"defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"high"}]}]})), |e| e).unwrap();
            assert_eq!(resolved.reasoning_effort, "high");
            assert_eq!(
                thread_start_params("/project", false, &resolved)["serviceTier"],
                speed.service_tier()
            );
            let saved: ModelSettings =
                serde_json::from_value(serde_json::to_value(&resolved).unwrap()).unwrap();
            assert_eq!(saved, resolved);
        }
    }

    #[test]
    fn standard_speed_overrides_global_fast_even_when_model_and_effort_are_default() {
        let pick = ModelChoice {
            speed: Some(TaskSpeed::Standard),
            ..Default::default()
        };
        let settings = resolve_model_settings::<String>(&json!({"config":{"model":"hidden","model_reasoning_effort":"max","service_tier":"fast"}}), &pick, |_| panic!("configured defaults need no model lookup"), |e| e).unwrap();
        assert_eq!(settings.model, "hidden");
        assert_eq!(settings.reasoning_effort, "max");
        assert_eq!(
            thread_start_params("/project", false, &settings)["serviceTier"],
            "default"
        );
    }

    #[test]
    fn a_model_without_fast_or_a_disabled_feature_is_rejected_before_thread_creation() {
        for config in [
            json!({"config":{"model":"a","model_reasoning_effort":"high"}}),
            json!({"config":{"model":"a","model_reasoning_effort":"high","features":{"fast_mode":false}}}),
        ] {
            let pick = ModelChoice {
                speed: Some(TaskSpeed::Fast),
                model: Some("a".into()),
                effort: None,
            };
            assert!(resolve_model_settings(&config, &pick, |_| Ok::<_, String>(json!({"data":[{"model":"a","serviceTiers":[],"defaultReasoningEffort":"high"}]})), |e| e).is_err());
        }
    }
}
