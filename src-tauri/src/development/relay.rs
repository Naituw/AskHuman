//! Credential-free delegation to the everyday instance's delivery channels.

use super::{routing, state, verification};
use crate::channels::{Channel, ConversationOrigin, Interruption, ResultSink};
use crate::models::{AskRequest, ChannelAction, ChannelResult, OutputFormat, QuestionAnswer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const VALID_FOR_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    version: u32,
    info: verification::VerificationInfo,
    expires_at_ms: u64,
    request_fingerprint: Option<String>,
}

fn grant_path(id: &str) -> Result<PathBuf, String> {
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| "invalid verification grant ID")?;
    if uuid.to_string() != id {
        return Err("non-canonical verification grant ID".into());
    }
    Ok(state::directory()?
        .join("relay-grants")
        .join(format!("{id}.json")))
}

pub fn system_target() -> Result<routing::Target, String> {
    let root = routing::inherited()?
        .and_then(|target| target.worktree)
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .and_then(|cwd| super::workspace::find_root(&cwd))
        })
        .ok_or("a formal relay requires an explicit development worktree")?;
    system_target_for(&root)
}

pub fn system_target_for(root: &Path) -> Result<routing::Target, String> {
    let workspace = super::workspace::read(root)?;
    let binary = workspace.system_binary;
    routing::check_capability(&binary).map_err(|error| {
        format!("formal remote relay is not ready: {error}; rebuilding Dev does not upgrade the formal installation, and no formal replacement was attempted")
    })?;
    Ok(routing::Target {
        version: if routing::is_fixture() { 2 } else { 1 },
        kind: routing::TargetKind::System,
        binary,
        home: state::system_home()?,
        worktree: None,
        reason: "explicit development delivery relay".into(),
        no_keychain: routing::is_fixture(),
        fixture: routing::fixture()?,
    })
}

pub fn authorize(info: &verification::VerificationInfo) -> Result<(), String> {
    preflight(&info.worktree)?;
    let path = grant_path(&info.id)?;
    let directory = path.parent().unwrap();
    let _lock = crate::file_lock::FileLock::exclusive(&directory.join("grants.lock"))
        .map_err(|e| e.to_string())?;
    let mut count = 0;
    for entry in std::fs::read_dir(directory)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        if entry.path().extension().is_none_or(|s| s != "json") {
            continue;
        }
        let expired = read_grant(&entry.path()).is_ok_and(|grant| {
            grant.expires_at_ms <= verification::now_ms()
                || verification::read_record(&grant.info.worktree, &grant.info.id)
                    .is_ok_and(|record| record.status != "pending")
        });
        if expired {
            let _ = std::fs::remove_file(entry.path());
        } else {
            count += 1;
        }
    }
    if count >= 256 {
        return Err("too many active development relay grants".into());
    }
    state::write_json(
        &path,
        &Grant {
            version: 1,
            info: info.clone(),
            expires_at_ms: verification::now_ms().saturating_add(VALID_FOR_MS),
            request_fingerprint: None,
        },
    )
}

fn read_grant(path: &Path) -> Result<Grant, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 {
        return Err("relay grant is too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid relay grant: {e}"))
}

pub fn has_grant(id: &str) -> bool {
    grant_path(id).is_ok_and(|path| path.is_file())
}

fn valid_relay_delivery(info: &verification::VerificationInfo) -> bool {
    info.relay
        && info.delivery.uses_formal_relay()
        && (!info.local_popup || info.delivery == verification::Delivery::Local)
}

pub fn validate(task: &mut crate::ipc::TaskRequest) -> Result<(), String> {
    let info = task
        .message
        .development
        .as_ref()
        .ok_or("relay metadata is missing")?;
    if !valid_relay_delivery(info) {
        return Err("request is not a remote development relay".into());
    }
    let target = routing::inherited()?.ok_or("relay daemon has no resolved target")?;
    if target.kind != routing::TargetKind::System
        || !state::same_path(&target.home, &state::system_home()?)
    {
        return Err("development relay must use the everyday system instance".into());
    }
    let fingerprint = serde_json::to_vec(&(
        &task.message,
        &task.questions,
        task.select_only,
        task.single,
    ))
    .map_err(|e| e.to_string())?;
    validate_grant(info, &fingerprint)?;
    strip_todos(&mut task.questions);
    task.record_history = false;
    task.stop_confirmation = false;
    task.whats_next = false;
    task.agent_kind = None;
    task.agent_session_id = None;
    task.agent_pid = None;
    task.caller_pid = 0;
    task.native_request_id = Some(format!("dev-relay:{}", info.id));
    task.mcp_instance_id = Some(format!("dev-relay:{}", info.id));
    task.from_mcp = true;
    task.project = info.worktree.to_string_lossy().to_string();
    task.caller_cwd = Some(info.worktree.to_string_lossy().to_string());
    task.source = format!(
        "Dev · {}",
        info.worktree
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    Ok(())
}

fn strip_todos(questions: &mut [crate::models::Question]) {
    for question in questions {
        for option in &mut question.predefined_options {
            option.todo_id = None;
            option.todo_text = None;
            option.todo_attachments.clear();
        }
    }
}

fn validate_grant(info: &verification::VerificationInfo, request: &[u8]) -> Result<(), String> {
    if !valid_relay_delivery(info) {
        return Err("invalid relay metadata".into());
    }
    let target = routing::inherited()?.ok_or("relay target is missing")?;
    if target.kind != routing::TargetKind::System
        || !state::same_path(&target.home, &state::system_home()?)
    {
        return Err("relay requires the formal instance".into());
    }
    let path = grant_path(&info.id)?;
    let _lock = crate::file_lock::FileLock::exclusive(&path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    if verification::read_record(&info.worktree, &info.id)?.status != "pending" {
        return Err("development request is no longer pending".into());
    }
    let mut grant = read_grant(&path)?;
    claim(
        &mut grant,
        info,
        format!("{:x}", Sha256::digest(request)),
        verification::now_ms(),
    )?;
    state::write_json(&path, &grant)
}

pub fn validate_confirm(task: &mut crate::ipc::ConfirmTask) -> Result<(), String> {
    let info = task
        .development
        .as_ref()
        .ok_or("relay permission metadata missing")?;
    validate_grant(
        info,
        &serde_json::to_vec(&task.spec).map_err(|e| e.to_string())?,
    )?;
    task.memory = None;
    task.popup_edit = None;
    task.agent_session_id = format!("dev-relay:{}", info.id);
    task.caller_pid = 0;
    task.project = info.worktree.to_string_lossy().into_owned();
    task.caller_cwd = None;
    task.source = format!(
        "Dev · {}",
        info.worktree
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    Ok(())
}

/// Query the formal daemon without Hello, so an incompatible peer can never be replaced.
pub async fn check_peer() -> Result<(), String> {
    let status = crate::client::request_status_result().await.map_err(|e|e.to_string())?
        .ok_or("the formal daemon is not running; start the formal instance before remote verification")?;
    if status.protocol_version != crate::ipc::PROTOCOL_VERSION
        || status.development_verification_version != super::CAPABILITY_VERSION
        || !status
            .fingerprint
            .is_some_and(|fp| fp.same_as(&crate::daemon::lifecycle::current_fingerprint()))
        || status.draining
    {
        return Err("the formal relay requires a compatible running formal daemon; no replacement was attempted".into());
    }
    if status.development_remote_outlets.is_empty() {
        return Err("the formal instance has no deliverable remote channel; configure one or explicitly select local delivery".into());
    }
    Ok(())
}

pub fn preflight(root: &Path) -> Result<(), String> {
    let target = system_target_for(root)?;
    let mut command = std::process::Command::new(&target.binary);
    routing::configure(&mut command, &target)?;
    super::clear_client_context(&mut command);
    verification::clear_native_context(&mut command);
    let mut child = command
        .arg("__dev-relay-preflight")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("formal relay preflight timed out".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "formal relay is unavailable: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "task", rename_all = "camelCase")]
enum Payload {
    Ask(Box<crate::ipc::TaskRequest>),
    Confirm(Box<crate::ipc::ConfirmTask>),
}

fn claim(
    grant: &mut Grant,
    info: &verification::VerificationInfo,
    fingerprint: String,
    now: u64,
) -> Result<(), String> {
    if !valid_relay_delivery(info) || !grant.info.delivery.uses_formal_relay() {
        return Err("invalid relay metadata".into());
    }
    let mut original = info.clone();
    original.relay = false;
    if grant.info.delivery == verification::Delivery::Local {
        // Whether the Dev popup actually opened is decided at runtime by the Dev daemon.
        original.local_popup = grant.info.local_popup;
    }
    if grant.version != 1
        || grant.expires_at_ms <= now
        || serde_json::to_value(&grant.info).map_err(|e| e.to_string())?
            != serde_json::to_value(&original).map_err(|e| e.to_string())?
    {
        return Err(
            "development relay grant expired or does not match this request and build".into(),
        );
    }
    if grant
        .request_fingerprint
        .as_ref()
        .is_some_and(|previous| previous != &fingerprint)
    {
        return Err("relay grant was already used for a different question".into());
    }
    grant.request_fingerprint = Some(fingerprint);
    Ok(())
}

fn payload_path(root: &Path, id: &str) -> Result<PathBuf, String> {
    grant_path(id)?;
    Ok(crate::dev_instance::instance_home(root)
        .join("state/relay")
        .join(format!("{id}.json")))
}

pub fn run_cli(root: &Path, id: &str) -> Result<(), String> {
    use std::io::Read;
    let path = payload_path(root, id)?;
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("relay request is too large".into());
    }
    let payload: Payload = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let info = match &payload {
        Payload::Ask(task) => task.message.development.as_deref(),
        Payload::Confirm(task) => task.development.as_deref(),
    }
    .ok_or("relay metadata missing")?;
    if info.id != id || !state::same_path(root, &info.worktree) {
        return Err("relay payload identity mismatch".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(check_peer())?;
    drop(runtime);
    match payload {
        Payload::Ask(mut task) => {
            validate(&mut task)?;
            crate::client::run_ask(*task)
        }
        Payload::Confirm(mut task) => {
            validate_confirm(&mut task)?;
            let result = crate::client::run_confirm(*task)
                .ok_or("formal permission relay ended without a human decision")?;
            println!(
                "{}",
                serde_json::to_string(&result).map_err(|e| e.to_string())?
            );
            Ok(())
        }
    }
}

pub struct RelayChannel {
    cancel: CancellationToken,
    local_popup: bool,
}

impl RelayChannel {
    pub fn new(local_popup: bool) -> Arc<Self> {
        Arc::new(Self {
            cancel: CancellationToken::new(),
            local_popup,
        })
    }
}

impl Channel for RelayChannel {
    fn id(&self) -> &str {
        "dev-relay"
    }

    fn start(&self, request: &AskRequest, _origin: &ConversationOrigin, sink: ResultSink) {
        let request = request.clone();
        let cancel = self.cancel.clone();
        let local_popup = self.local_popup;
        tokio::spawn(async move {
            if let Err(error) = forward(request, local_popup, cancel.clone(), sink.clone()).await {
                if !cancel.is_cancelled() {
                    sink.surface_lost("dev-relay", &error);
                }
            }
            report_interrupted(&cancel, &sink).await;
        });
    }

    fn interrupt(&self, _reason: &Interruption) {
        self.cancel.cancel();
    }
}

/// An interrupted remote surface tells the coordinator once it has stopped. A cancelled request
/// is held until every such surface reports in (or the finalize timeout passes). The relay draws
/// nothing itself — the everyday daemon repaints its own cards — so it reports as soon as its
/// delegated process is gone; staying silent only made every cancelled relay wait out the timeout.
async fn report_interrupted(cancel: &CancellationToken, sink: &ResultSink) {
    if !cancel.is_cancelled() {
        return;
    }
    // The coordinator counts the surfaces it waits for right after interrupting them, and a report
    // sent before that is lost. A short pause lets the count land first.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    sink.notify_finalized();
}

async fn forward(
    request: AskRequest,
    local_popup: bool,
    cancel: CancellationToken,
    sink: ResultSink,
) -> Result<(), String> {
    let mut info = request
        .message
        .development
        .clone()
        .ok_or("Dev relay metadata missing")?;
    info.relay = true;
    info.local_popup = local_popup && info.delivery == verification::Delivery::Local;
    let system = system_target_for(&info.worktree)?;
    let mut message = request.message.clone();
    message.development = Some(info.clone());
    let label = if crate::i18n::Lang::current() == crate::i18n::Lang::Zh {
        "开发验收"
    } else {
        "Development verification"
    };
    message.text = format!(
        "{label} · {} · {}\n\n{}",
        info.worktree
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        crate::local_time::absolute((info.build.created_at_ms / 1000) as i64)
            .unwrap_or_else(|| info.build.created_at_ms.to_string()),
        message.text
    );
    let mut task = crate::ipc::TaskRequest {
        caller_cwd: Some(info.worktree.to_string_lossy().to_string()),
        native_request_id: None,
        message,
        questions: request.questions.clone(),
        is_markdown: request.is_markdown,
        source: "Dev".into(),
        lang: crate::i18n::Lang::current().code().into(),
        project: info.worktree.to_string_lossy().to_string(),
        select_only: request.select_only,
        single: request.single,
        output_format: OutputFormat::Json,
        record_history: false,
        stop_confirmation: false,
        stop_interject: false,
        agent_kind: None,
        agent_session_id: None,
        agent_session_candidate: None,
        mcp_instance_id: None,
        agent_pid: None,
        caller_pid: 0,
        from_mcp: true,
        perf_id: String::new(),
        perf_autodismiss: false,
        whats_next: false,
        whats_next_handoff: None,
        rex_block: None,
        rex_server: None,
        r#async: false,
        note_id: None,
        ask_user_question: false,
        escalate: false,
        escalation_reason: None,
    };
    let path = payload_path(&info.worktree, &info.id)?;
    strip_todos(&mut task.questions);
    state::write_json(&path, &Payload::Ask(Box::new(task)))?;
    let mut command = std::process::Command::new(&system.binary);
    routing::configure(&mut command, &system)?;
    verification::clear_native_context(&mut command);
    command.arg("__dev-relay").arg(&info.worktree).arg(&info.id);
    let output = tokio::time::timeout(
        std::time::Duration::from_millis(VALID_FOR_MS),
        crate::mcp::ask::capture_output(command.into(), cancel.clone()),
    )
    .await;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(grant_path(&info.id)?);
    let output = output
        .map_err(|_| "development relay expired")?
        .map_err(|error| match error {
            crate::mcp::ask::CaptureError::Cancelled => "development relay cancelled".to_string(),
            crate::mcp::ask::CaptureError::Io(error) => error.to_string(),
        })?;
    if !output.status.success() {
        return Err(format!(
            "development delivery failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    if cancel.is_cancelled() {
        return Err("development relay cancelled".into());
    }
    let result = decode_result(&output.stdout, &request, &info)?;
    sink.submit(result);
    Ok(())
}

pub fn start_confirm(
    entry: Arc<crate::daemon::request::ConfirmEntry>,
    mut task: crate::ipc::ConfirmTask,
    local_popup: bool,
) {
    entry.start_delivery("dev-relay");
    tokio::spawn(async move {
        let result = async {
            let info = task.development.as_mut().ok_or("permission relay metadata missing")?;
            info.relay = true;
            info.local_popup = local_popup && info.delivery == verification::Delivery::Local;
            let info = info.clone();
            let system = system_target_for(&info.worktree)?;
            task.memory = None;
            task.popup_edit = None;
            task.agent_session_id = format!("dev-relay:{}", info.id);
            task.caller_pid = 0;
            task.spec.title = format!("Dev · {} · {}", info.worktree.file_name().unwrap_or_default().to_string_lossy(), task.spec.title);
            let path = payload_path(&info.worktree, &info.id)?;
            state::write_json(&path, &Payload::Confirm(Box::new(task)))?;
            let mut command = std::process::Command::new(&system.binary);
            routing::configure(&mut command, &system)?;
            super::clear_client_context(&mut command);
            verification::clear_native_context(&mut command);
            command.arg("__dev-relay").arg(&info.worktree).arg(&info.id);
            let cancel = CancellationToken::new();
            let output = tokio::select! {
                output = crate::mcp::ask::capture_output(command.into(), cancel.clone()) => output,
                _ = async {
                    loop {
                        if entry.coordinator.is_terminal() { break; }
                        tokio::select! { _ = entry.cancel.notified() => break, _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {} }
                    }
                } => { cancel.cancel(); Err(crate::mcp::ask::CaptureError::Cancelled) }
            };
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(grant_path(&info.id)?);
            let output = output.map_err(|_|"permission relay cancelled or disconnected")?;
            if !output.status.success() { return Err(format!("permission relay failed: {}", String::from_utf8_lossy(&output.stderr).trim())); }
            let result: crate::models::ConfirmResult = serde_json::from_slice(&output.stdout).map_err(|e|e.to_string())?;
            let index = entry.request.choices.iter().position(|choice|choice.id == result.action_id).ok_or("permission relay returned an unknown action")?;
            entry.coordinator.submit_wire(index, result.comment, "dev-relay")?;
            Ok::<(), String>(())
        }.await;
        if let Err(error) = result {
            eprintln!("AskHuman: {error}");
            if entry.mark_failed("dev-relay", error) {
                entry
                    .coordinator
                    .fallback(crate::models::ConfirmFallbackReason::NoAvailableChannel);
            }
        }
    });
}

fn decode_attachment_annotations(
    value: &serde_json::Value,
    request: &AskRequest,
) -> (
    Vec<crate::annotations::AttachmentAnnotationGroup>,
    std::collections::HashMap<String, PathBuf>,
) {
    use crate::annotations::{
        AttachmentAnnotationGroup, AttachmentAnnotationTarget, HtmlAnnotationEntry, HtmlViewport,
        ImageMark, TextAttachmentEntry,
    };
    let mut groups = Vec::new();
    let mut reply_originals = std::collections::HashMap::new();
    let Some(items) = value
        .get("attachment_annotations")
        .and_then(serde_json::Value::as_array)
    else {
        return (groups, reply_originals);
    };
    let attachment_target = |target_kind: &str, path: &str| -> AttachmentAnnotationTarget {
        if target_kind == "linkedFile" {
            AttachmentAnnotationTarget::LinkedFile {
                path: path.to_string(),
                name: None,
            }
        } else {
            let index = request
                .message
                .files
                .iter()
                .position(|file| file.path == path || file.name == path);
            AttachmentAnnotationTarget::Attachment {
                index,
                path: Some(path.to_string()),
                asset_id: None,
                name: None,
            }
        }
    };
    for item in items {
        let Some(kind) = item.get("kind").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let target_kind = item
            .get("targetKind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("attachment");
        match kind {
            "text" => {
                let Some(path) = item.get("path").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Ok(entries) = serde_json::from_value::<Vec<TextAttachmentEntry>>(
                    item.get("entries").cloned().unwrap_or_default(),
                ) else {
                    continue;
                };
                if !entries.is_empty() {
                    groups.push(AttachmentAnnotationGroup::Text {
                        target: attachment_target(target_kind, path),
                        entries,
                    });
                }
            }
            "image" => {
                let Ok(marks) = serde_json::from_value::<Vec<ImageMark>>(
                    item.get("marks").cloned().unwrap_or_default(),
                ) else {
                    continue;
                };
                if marks.is_empty() {
                    continue;
                }
                let target = if target_kind == "replyImage" {
                    let Some(question_index) = item
                        .get("questionIndex")
                        .and_then(serde_json::Value::as_u64)
                        .map(|n| n as usize)
                    else {
                        continue;
                    };
                    let image_index = item
                        .get("imageIndex")
                        .and_then(serde_json::Value::as_u64)
                        .map(|n| n as usize);
                    if let (Some(annotated), Some(original)) = (
                        item.get("annotatedPath")
                            .and_then(serde_json::Value::as_str),
                        item.get("originalPath").and_then(serde_json::Value::as_str),
                    ) {
                        // Prefer the clean unbaked source so the Dev daemon bakes marks once.
                        reply_originals.insert(annotated.to_string(), PathBuf::from(original));
                    }
                    AttachmentAnnotationTarget::ReplyImage {
                        question_index,
                        image_index,
                        image_id: None,
                        upload_id: None,
                        filename: None,
                    }
                } else {
                    let Some(path) = item
                        .get("originalPath")
                        .or_else(|| item.get("path"))
                        .and_then(serde_json::Value::as_str)
                    else {
                        continue;
                    };
                    attachment_target(target_kind, path)
                };
                groups.push(AttachmentAnnotationGroup::Image {
                    target,
                    marks,
                    annotated_path: None,
                    original_path: None,
                    baked_width: None,
                    baked_height: None,
                    natural_width: None,
                    natural_height: None,
                });
            }
            "html" => {
                let Ok(target) = serde_json::from_value::<AttachmentAnnotationTarget>(
                    item.get("target").cloned().unwrap_or_default(),
                ) else {
                    continue;
                };
                let viewport = item
                    .get("viewport")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<HtmlViewport>(v).ok());
                let Ok(entries) = serde_json::from_value::<Vec<HtmlAnnotationEntry>>(
                    item.get("entries").cloned().unwrap_or_default(),
                ) else {
                    continue;
                };
                if !entries.is_empty() {
                    groups.push(AttachmentAnnotationGroup::Html {
                        target,
                        viewport,
                        entries,
                    });
                }
            }
            _ => {}
        }
    }
    (groups, reply_originals)
}

fn decode_result(
    bytes: &[u8],
    request: &AskRequest,
    info: &verification::VerificationInfo,
) -> Result<ChannelResult, String> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("relay result is too large".into());
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let action = match value["action"].as_str() {
        Some("answer") => ChannelAction::Send,
        Some("cancel") => ChannelAction::Cancel,
        _ => return Err("relay returned no human decision".into()),
    };
    let annotations: Vec<crate::annotations::UserAnnotation> = if action == ChannelAction::Send {
        value
            .get("user_annotations")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (attachment_annotations, reply_originals) = if action == ChannelAction::Send {
        decode_attachment_annotations(&value, request)
    } else {
        (Vec::new(), std::collections::HashMap::new())
    };
    let mut answers = vec![QuestionAnswer::default(); request.questions.len()];
    let mut attachment_bytes = 0u64;
    let mut attachment_count = 0usize;
    if let Some(values) = value["answers"].as_array() {
        let mut seen = std::collections::HashSet::new();
        for value in values {
            let index = value["question_index"]
                .as_u64()
                .ok_or("relay answer has no question index")? as usize;
            if index >= answers.len() || !seen.insert(index) {
                return Err("relay answer question index is invalid".into());
            }
            answers[index].selected_options = if value["selected_options"].is_null() {
                vec![]
            } else {
                serde_json::from_value(value["selected_options"].clone())
                    .map_err(|_| "relay returned invalid selected options")?
            };
            answers[index].user_input = value["user_input"].as_str().map(str::to_string);
            if let Some(files) = value["files"].as_array() {
                if files.len() > 32 {
                    return Err("relay returned too many attachments".into());
                }
                for (file_index, file) in files.iter().enumerate() {
                    let raw = file.as_str().ok_or("relay attachment is not a path")?;
                    let path = reply_originals
                        .get(raw)
                        .filter(|candidate| candidate.is_absolute() && candidate.is_file())
                        .cloned()
                        .unwrap_or_else(|| PathBuf::from(raw));
                    let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
                    if !path.is_absolute()
                        || !metadata.is_file()
                        || metadata.len() > 100 * 1024 * 1024
                    {
                        return Err("relay attachment is not an allowed file".into());
                    }
                    attachment_count += 1;
                    attachment_bytes = attachment_bytes.saturating_add(metadata.len());
                    if attachment_count > 128 || attachment_bytes > 200 * 1024 * 1024 {
                        return Err("relay attachments exceed the request budget".into());
                    }
                    let directory = crate::dev_instance::instance_home(&info.worktree)
                        .join("state/verifications")
                        .join(&info.id)
                        .join(format!("q{index}"));
                    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                    let name = path
                        .file_name()
                        .ok_or("attachment has no filename")?
                        .to_string_lossy();
                    let target = directory.join(format!("{file_index}-{name}"));
                    std::fs::copy(&path, &target).map_err(|e| e.to_string())?;
                    let extension = target
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    let media_type = match extension.as_str() {
                        "png" => Some("image/png"),
                        "jpg" | "jpeg" => Some("image/jpeg"),
                        "webp" => Some("image/webp"),
                        "gif" => Some("image/gif"),
                        _ => None,
                    };
                    if let Some(media_type) = media_type {
                        use base64::Engine;
                        let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
                        answers[index].images.push(crate::models::ImageAttachment {
                            data: base64::engine::general_purpose::STANDARD.encode(bytes),
                            media_type: media_type.into(),
                            filename: Some(name.to_string()),
                        });
                    } else {
                        answers[index]
                            .files
                            .push(target.to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    Ok(ChannelResult {
        action,
        answers,
        source_channel_id: "dev-relay".into(),
        annotations,
        attachment_annotations,
        interjections: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path) -> (AskRequest, verification::VerificationInfo) {
        let request = AskRequest::new(
            crate::models::MessagePrompt::default(),
            vec![
                crate::models::Question::new("first".into(), vec![]),
                crate::models::Question::new("second".into(), vec![]),
            ],
            false,
        );
        let info = verification::VerificationInfo {
            id: uuid::Uuid::new_v4().to_string(),
            worktree: root.into(),
            delivery: verification::Delivery::Remote,
            relay: false,
            local_popup: false,
            test_profile: None,
            diagnostics: None,
            build: super::super::build::BuildInfo {
                version: 1,
                worktree: root.into(),
                binary: root.join("AskHuman"),
                source_fingerprint: "source".into(),
                binary_fingerprint: "binary".into(),
                git_commit: None,
                created_at_ms: 0,
            },
        };
        (request, info)
    }
    #[test]
    fn sparse_answers_keep_the_original_question_indices_and_image_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let (request, info) = fixture(temp.path());
        let path = temp.path().join("image.png");
        std::fs::write(&path, b"image payload").unwrap();
        let value = serde_json::json!({"action":"answer","answers":[{"question_index":1,"selected_options":["B"],"files":[path]}]});
        let result = decode_result(&serde_json::to_vec(&value).unwrap(), &request, &info).unwrap();
        assert!(result.answers[0].is_empty());
        assert_eq!(result.answers[1].selected_options, vec!["B"]);
        assert_eq!(result.answers[1].images.len(), 1);
        assert!(result.answers[1].files.is_empty());
    }
    #[test]
    fn duplicate_or_out_of_range_answers_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let (request, info) = fixture(temp.path());
        for indices in [vec![0, 0], vec![2]] {
            let value = serde_json::json!({"action":"answer","answers":indices.into_iter().map(|i|serde_json::json!({"question_index":i})).collect::<Vec<_>>()});
            assert!(decode_result(&serde_json::to_vec(&value).unwrap(), &request, &info).is_err());
        }
    }
    #[test]
    fn missing_decision_and_invalid_options_are_errors() {
        let temp = tempfile::tempdir().unwrap();
        let (request, info) = fixture(temp.path());
        for value in [
            serde_json::json!({"error":"offline"}),
            serde_json::json!({"action":"answer","answers":[{"question_index":0,"selected_options":123}]}),
        ] {
            assert!(decode_result(&serde_json::to_vec(&value).unwrap(), &request, &info).is_err());
        }
        assert!(matches!(
            decode_result(br#"{"action":"cancel"}"#, &request, &info)
                .unwrap()
                .action,
            ChannelAction::Cancel
        ));
    }
    #[tokio::test]
    async fn a_cancelled_relay_reports_in_so_cancellation_does_not_wait_out_the_timeout() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = crate::app::coordinator::Coordinator::new_ipc(
            AskRequest::new(
                crate::models::MessagePrompt::new("context".into(), Vec::new()),
                vec![crate::models::Question::new("question".into(), Vec::new())],
                true,
            ),
            crate::i18n::Lang::En,
            tx,
            "/project".into(),
            "Dev".into(),
            crate::app::coordinator::HistoryBinding::default(),
            false,
        );
        let relay = RelayChannel::new(false);
        coordinator.register(relay.clone());
        // The coordinator interrupts the relay and starts counting the surfaces it must wait for.
        coordinator.cancel_request("Caller".into(), "caller");
        assert!(relay.cancel.is_cancelled());
        // The relay is counted: until it reports in, the cancelled request is still held.
        assert!(tokio::time::timeout(
            std::time::Duration::from_millis(200),
            coordinator.wait_for_finalizers(),
        )
        .await
        .is_err());
        report_interrupted(&relay.cancel, &coordinator).await;
        // Without the report this waits for the whole finalize timeout and then fails.
        let finalized = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            coordinator.wait_for_finalizers(),
        )
        .await
        .expect("a reported relay must not hold the cancelled request");
        assert!(finalized);
    }

    #[test]
    fn relay_grants_bind_one_worktree_build_question_and_expiry() {
        let root = tempfile::tempdir().unwrap();
        let (_, info) = fixture(root.path());
        let mut grant = Grant {
            version: 1,
            info: info.clone(),
            expires_at_ms: 100,
            request_fingerprint: None,
        };
        let mut presented = info.clone();
        presented.relay = true;
        claim(&mut grant, &presented, "same question".into(), 50).unwrap();
        claim(&mut grant, &presented, "same question".into(), 51).unwrap();
        assert!(claim(&mut grant, &presented, "different question".into(), 51).is_err());
        assert!(claim(&mut grant, &presented, "same question".into(), 100).is_err());
        presented.build.binary_fingerprint = "different build".into();
        assert!(claim(&mut grant, &presented, "same question".into(), 51).is_err());
        presented = info;
        presented.worktree = root.path().join("other");
        assert!(claim(&mut grant, &presented, "same question".into(), 51).is_err());
    }

    #[test]
    fn parallel_local_relay_grants_allow_runtime_local_popup_flag_only_for_local_delivery() {
        let root = tempfile::tempdir().unwrap();
        let (_, mut info) = fixture(root.path());
        info.delivery = verification::Delivery::Local;
        let mut grant = Grant {
            version: 1,
            info: info.clone(),
            expires_at_ms: 100,
            request_fingerprint: None,
        };
        let mut with_popup = info.clone();
        with_popup.relay = true;
        with_popup.local_popup = true;
        claim(&mut grant, &with_popup, "same question".into(), 50).unwrap();
        let mut without_popup = info.clone();
        without_popup.relay = true;
        without_popup.local_popup = false;
        claim(&mut grant, &without_popup, "same question".into(), 51).unwrap();

        // A Remote grant must never claim a local Dev popup is open.
        let (_, remote_info) = fixture(root.path());
        let mut remote_grant = Grant {
            version: 1,
            info: remote_info.clone(),
            expires_at_ms: 100,
            request_fingerprint: None,
        };
        let mut spoofed = remote_info;
        spoofed.relay = true;
        spoofed.local_popup = true;
        assert!(claim(&mut remote_grant, &spoofed, "q".into(), 50).is_err());

        // LocalOnly and Channels grants are never valid for formal relay.
        for disallowed in [
            verification::Delivery::LocalOnly,
            verification::Delivery::Channels,
        ] {
            let (_, mut bad) = fixture(root.path());
            bad.delivery = disallowed;
            let mut bad_grant = Grant {
                version: 1,
                info: bad.clone(),
                expires_at_ms: 100,
                request_fingerprint: None,
            };
            bad.relay = true;
            assert!(claim(&mut bad_grant, &bad, "q".into(), 50).is_err());
        }
    }

    #[test]
    fn decode_result_preserves_user_and_attachment_annotations() {
        let temp = tempfile::tempdir().unwrap();
        let (mut request, info) = fixture(temp.path());
        let doc = temp.path().join("notes.md");
        std::fs::write(&doc, "# Doc\nhello").unwrap();
        let orig_img = temp.path().join("clean.png");
        let baked_img = temp.path().join("baked.png");
        std::fs::write(&orig_img, b"clean bytes").unwrap();
        std::fs::write(&baked_img, b"baked bytes").unwrap();
        request.message.files.push(crate::models::FileAttachment {
            path: doc.to_string_lossy().to_string(),
            name: "notes.md".into(),
            size: 11,
            is_image: false,
        });
        let rendered_groups = crate::annotations::render_json_attachment_annotations(&[
            crate::annotations::AttachmentAnnotationGroup::Text {
                target: crate::annotations::AttachmentAnnotationTarget::Attachment {
                    index: Some(0),
                    path: Some(doc.to_string_lossy().to_string()),
                    asset_id: None,
                    name: Some("notes.md".into()),
                },
                entries: vec![crate::annotations::TextAttachmentEntry {
                    quote: "hello".into(),
                    note: "doc note".into(),
                    view_mode: Some(crate::annotations::TextAnnotationViewMode::Rendered),
                    line_start: None,
                    line_end: None,
                    heading: None,
                    diff_side: None,
                    start: None,
                    end: None,
                }],
            },
            crate::annotations::AttachmentAnnotationGroup::Image {
                target: crate::annotations::AttachmentAnnotationTarget::ReplyImage {
                    question_index: 0,
                    image_index: Some(0),
                    image_id: None,
                    upload_id: None,
                    filename: None,
                },
                marks: vec![crate::annotations::ImageMark {
                    number: 1,
                    geometry: crate::annotations::ImageMarkGeometry::Pin { x: 0.5, y: 0.5 },
                    note: Some("here".into()),
                }],
                annotated_path: Some(baked_img.to_string_lossy().to_string()),
                original_path: Some(orig_img.to_string_lossy().to_string()),
                baked_width: Some(100),
                baked_height: Some(100),
                natural_width: Some(100),
                natural_height: Some(100),
            },
            crate::annotations::AttachmentAnnotationGroup::Html {
                target: crate::annotations::AttachmentAnnotationTarget::InlineHtml {
                    block_index: 0,
                    label: Some("Card".into()),
                },
                viewport: Some(crate::annotations::HtmlViewport {
                    width: 800,
                    height: 600,
                }),
                entries: vec![crate::annotations::HtmlAnnotationEntry {
                    number: 1,
                    payload: crate::annotations::HtmlAnnotationKind::Text {
                        quote: "Card".into(),
                        prefix: None,
                        suffix: None,
                        label: "h1".into(),
                        selector: "h1".into(),
                        bbox: None,
                    },
                    note: Some("align".into()),
                }],
            },
        ]);
        let value = serde_json::json!({
            "action": "answer",
            "answers": [{"question_index": 0, "user_input": "checked", "files": [baked_img]}],
            "user_annotations": [{"quote": "hello", "note": "fix typo"}],
            "attachment_annotations": rendered_groups,
        });
        let result = decode_result(&serde_json::to_vec(&value).unwrap(), &request, &info).unwrap();
        assert_eq!(result.annotations.len(), 1);
        assert_eq!(result.annotations[0].note, "fix typo");
        assert_eq!(result.attachment_annotations.len(), 3);
        // Reply image copied the clean original rather than the already-baked file.
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&result.answers[0].images[0].data)
            .unwrap();
        assert_eq!(decoded, b"clean bytes");
    }
}
