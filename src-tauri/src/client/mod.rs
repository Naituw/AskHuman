//! CLI 作为 Daemon 客户端：连接 / 握手 / 按需自启 / 换新重连，以及 status·stop 辅助。
//!
//! Phase 0：仅提供连通性原语（ensure_running / request_status / request_stop）。
//! 任务提交（submit）将在 Phase 1 接入。

pub mod composer;
pub mod diagnostics;
pub(crate) mod recovery;

use crate::daemon::lifecycle;
use crate::daemon::spawn;
use crate::ipc::{
    self, transport, ClientHello, ClientMsg, DetectRequest, HelloStatus, ServerMsg, StatusInfo,
};
use std::io::{Error, ErrorKind};
use std::time::{Duration, Instant};
use tokio::io::BufReader;
use transport::{OwnedReadHalf, OwnedWriteHalf};

type Reader = BufReader<OwnedReadHalf>;

/// How long one Hello, Status or Stop exchange (connect, write and read together) may take.
///
/// A healthy daemon answers in milliseconds. The bound exists for a daemon that accepts the
/// connection and then says nothing, which is how a wedged one looks from outside; without it every
/// client that probes the daemon, including `daemon restart`, waits on it for as long as it stays
/// wedged.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Run `exchange`, or fail with [`ErrorKind::TimedOut`] once `limit` has passed.
///
/// `TimedOut` is how callers tell a daemon that is alive but silent from one that is absent
/// (`Ok(None)` from [`request_status_result`]) and from one that answered wrongly.
async fn within<T>(
    limit: Duration,
    what: &str,
    exchange: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    match tokio::time::timeout(limit, exchange).await {
        Ok(result) => result,
        Err(_) => Err(Error::new(
            ErrorKind::TimedOut,
            format!(
                "{what}: the daemon accepted the connection but did not answer within {}s",
                limit.as_secs()
            ),
        )),
    }
}

/// 本进程的握手信息。
fn hello() -> ClientHello {
    ClientHello {
        protocol_version: ipc::PROTOCOL_VERSION,
        client_version: env!("CARGO_PKG_VERSION").to_string(),
        binary_path: std::env::current_exe()
            .ok()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        fingerprint: lifecycle::current_fingerprint(),
        pid: std::process::id(),
    }
}

/// 连接并拆分读写半。
async fn connect_split() -> std::io::Result<(Reader, OwnedWriteHalf)> {
    let stream = connect_stream().await?;
    let (reader, writer) = stream.into_split();
    Ok((BufReader::new(reader), writer))
}

/// Fixture-aware outbound connection shared by CLI and graphical clients.
pub(crate) async fn connect_stream() -> std::io::Result<transport::Stream> {
    if crate::development::routing::is_fixture() {
        let (mut reader, mut writer) = connect_split_unchecked().await?;
        ipc::write_msg(&mut writer, &ClientMsg::Status).await?;
        let status =
            tokio::time::timeout(Duration::from_secs(3), read_status_response(&mut reader))
                .await
                .map_err(|_| {
                    Error::new(ErrorKind::TimedOut, "System fixture peer probe timed out")
                })??;
        validate_fixture_peer(&status)?;
    }
    transport::connect().await
}

async fn connect_split_unchecked() -> std::io::Result<(Reader, OwnedWriteHalf)> {
    let stream = transport::connect().await?;
    let (r, w) = stream.into_split();
    Ok((BufReader::new(r), w))
}

fn validate_fixture_peer(status: &StatusInfo) -> std::io::Result<()> {
    if let Some(expected) = crate::development::routing::fixture().map_err(Error::other)? {
        if status.system_fixture.as_ref() != Some(&expected) {
            return Err(Error::new(ErrorKind::PermissionDenied, "daemon System fixture identity is missing or does not match; no business request was sent"));
        }
    }
    Ok(())
}

/// 连一次并握手，返回握手状态（连不上、无应答或应答异常返回 None）。
///
/// Bounded by [`HANDSHAKE_TIMEOUT`]: a daemon that does not answer is the same as no daemon to the
/// callers, which then walk their start / replace ladder.
async fn hello_status() -> Option<HelloStatus> {
    within(HANDSHAKE_TIMEOUT, "Hello", async {
        let (mut reader, mut writer) = connect_split().await?;
        hello_over(&mut reader, &mut writer).await
    })
    .await
    .ok()
}

async fn hello_over<R, W>(reader: &mut R, writer: &mut W) -> std::io::Result<HelloStatus>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    ipc::write_msg(writer, &ClientMsg::Hello(hello())).await?;
    match ipc::read_msg::<_, ServerMsg>(reader).await? {
        Some(ServerMsg::HelloAck(ack)) => Ok(ack.status),
        _ => Err(Error::new(
            ErrorKind::InvalidData,
            "unexpected daemon Hello response",
        )),
    }
}

/// 确保 Daemon 在运行且为当前二进制版本；必要时自启 / 等旧实例换新。
pub async fn ensure_running() -> std::io::Result<()> {
    // A mismatched existing fixture peer must not be replaced through the Hello path.
    if crate::development::routing::is_fixture() {
        request_status_result().await?;
    }
    ensure_running_inner().await?;
    if crate::development::routing::inherited()
        .map_err(Error::other)?
        .is_some_and(|target| target.kind == crate::development::routing::TargetKind::Dev)
    {
        require_development_peer().await?;
    }
    Ok(())
}

fn development_peer_matches(
    status: &StatusInfo,
    expected: crate::daemon::lifecycle::Fingerprint,
) -> bool {
    status.development_verification_version == crate::development::CAPABILITY_VERSION
        && status
            .fingerprint
            .is_some_and(|fingerprint| fingerprint.same_as(&expected))
}

async fn require_development_peer() -> std::io::Result<()> {
    let status = request_status_result()
        .await?
        .ok_or_else(|| Error::other("selected development daemon is unavailable"))?;
    if !development_peer_matches(&status, crate::daemon::lifecycle::current_fingerprint()) {
        return Err(Error::other("Dev verification requires a compatible daemon running this exact build; restart the selected instance before verification"));
    }
    Ok(())
}

async fn background_peer_ready() -> bool {
    if ensure_running().await.is_ok() {
        return true;
    }
    let dev = crate::development::routing::inherited()
        .ok()
        .flatten()
        .is_some_and(|t| t.kind == crate::development::routing::TargetKind::Dev);
    // Lifecycle reports may still reach a draining peer, provided it is the verified Dev build.
    !dev || require_development_peer().await.is_ok()
}

pub(crate) async fn open_inbox() -> Result<(), String> {
    open_inbox_target("").await
}

pub(crate) async fn open_inbox_target(request_id: &str) -> Result<(), String> {
    ensure_running().await.map_err(|e| e.to_string())?;
    let (_, mut writer) = connect_split().await.map_err(|e| e.to_string())?;
    ipc::write_msg(
        &mut writer,
        &ClientMsg::FocusRequest {
            request_id: String::new(),
            settings_tab: None,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    if !request_id.is_empty() {
        ipc::write_msg(
            &mut writer,
            &ClientMsg::FocusRequest {
                request_id: request_id.to_owned(),
                settings_tab: None,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Unlike a normal focus request, opening settings needs to know when to use
/// the standalone window instead (including a peer without settings routing).
pub(crate) async fn open_inbox_settings(tab: Option<&str>) -> std::io::Result<()> {
    ensure_running().await?;
    let (mut reader, mut writer) = connect_split().await?;
    ipc::write_msg(
        &mut writer,
        &ClientMsg::FocusRequest {
            request_id: String::new(),
            settings_tab: Some(tab.unwrap_or_default().to_owned()),
        },
    )
    .await?;
    // An older peer ignores settings_tab. A status response then signals fallback
    // without depending on half-close semantics on Windows named pipes.
    ipc::write_msg(&mut writer, &ClientMsg::Status).await?;
    match within(
        HANDSHAKE_TIMEOUT * 2,
        "Settings",
        ipc::read_msg::<_, ServerMsg>(&mut reader),
    )
    .await?
    {
        Some(ServerMsg::Accepted { .. }) => Ok(()),
        _ => Err(Error::other("workspace settings unavailable")),
    }
}

async fn ensure_running_inner() -> std::io::Result<()> {
    // 1. 已在运行且 Ok → 直接用。
    match hello_status().await {
        Some(HelloStatus::Ok) => return Ok(()),
        Some(HelloStatus::Restarting) => {
            // 旧实例将自行退出；等它下线后再拉起新的。
            wait_until_down(Duration::from_secs(5)).await;
        }
        // 排空中：快速返回错误（本函数被设置进程 Detect 等复用，不能无限阻塞）；
        // 需要等待的调用方（run_ask / stop / restart）自行处理排空等待。
        Some(HelloStatus::Draining) => {
            return Err(Error::new(ErrorKind::WouldBlock, "daemon is draining"));
        }
        None => {}
    }

    // 2. Start it, serialized across processes. Right after a drain exit, several clients notice
    //    the gap within the same few hundred milliseconds (agent hooks, the GUI Host, other
    //    waiting CLIs). Without the lock each of them would spawn its own daemon and, on macOS,
    //    `launchctl bootout` the instance a sibling had just started; here the queued starters
    //    re-check after the winner is ready and simply reuse it.
    let _spawn_guard = acquire_spawn_lock().await;
    match hello_status().await {
        Some(HelloStatus::Ok) => return Ok(()),
        Some(HelloStatus::Draining) => {
            return Err(Error::new(ErrorKind::WouldBlock, "daemon is draining"));
        }
        Some(HelloStatus::Restarting) => wait_until_down(Duration::from_secs(5)).await,
        None => {}
    }
    spawn::spawn_detached(spawn::SpawnPolicy::ReuseAlive).await?;
    if wait_ready(Duration::from_secs(5)).await {
        return Ok(());
    }
    // A daemon process may be alive yet never answer (wedged, stale socket path). `ReuseAlive`
    // left it untouched; fall back to the replacing spawn so `restart --force` and plain asks can
    // still recover, exactly as before serialization existed.
    spawn::spawn_detached(spawn::SpawnPolicy::Replace).await?;
    if wait_ready(Duration::from_secs(5)).await {
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::TimedOut,
        "daemon did not become ready in time",
    ))
}

/// Poll Hello until the daemon answers `Ok` or `max` elapses.
async fn wait_ready(max: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < max {
        if let Some(HelloStatus::Ok) = hello_status().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Take the cross-process spawn lock, waiting for a sibling starter to finish (it holds the lock
/// through the platform launch retries and the ready timeouts above). Best-effort: if the lock
/// cannot be taken in time or the filesystem refuses, proceed unlocked rather than fail the ask.
async fn acquire_spawn_lock() -> Option<crate::file_lock::FileLock> {
    let path = lifecycle::spawn_lock_path();
    let wait_secs = if cfg!(target_os = "macos") { 25 } else { 12 };
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    loop {
        match crate::file_lock::FileLock::try_exclusive(&path) {
            Ok(Some(lock)) => return Some(lock),
            Ok(None) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok(None) | Err(_) => return None,
        }
    }
}

/// Best-effort status API retained for callers that treat every failure as unavailable.
pub async fn request_status() -> Option<StatusInfo> {
    request_status_result().await.ok().flatten()
}

/// Query without starting the daemon. Only an absent/refused endpoint returns `Ok(None)`;
/// connection permission errors, failed exchanges and invalid responses retain their cause.
///
/// A daemon that accepts the connection but does not answer within [`HANDSHAKE_TIMEOUT`] is
/// `Err(ErrorKind::TimedOut)`: alive but silent, which is not the same as absent.
pub async fn request_status_result() -> std::io::Result<Option<StatusInfo>> {
    within(HANDSHAKE_TIMEOUT, "Status", status_exchange()).await
}

async fn status_exchange() -> std::io::Result<Option<StatusInfo>> {
    let (mut reader, mut writer) = match connect_split_unchecked().await {
        Ok(connection) => connection,
        Err(error) if diagnostics::is_not_running(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    ipc::write_msg(&mut writer, &ClientMsg::Status).await?;
    let info = if crate::development::routing::is_fixture() {
        tokio::time::timeout(Duration::from_secs(3), read_status_response(&mut reader))
            .await
            .map_err(|_| {
                Error::new(ErrorKind::TimedOut, "System fixture status probe timed out")
            })??
    } else {
        read_status_response(&mut reader).await?
    };
    validate_fixture_peer(&info)?;
    Ok(Some(info))
}

async fn read_status_response<R>(reader: &mut R) -> std::io::Result<StatusInfo>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    match ipc::read_msg::<_, ServerMsg>(reader).await? {
        Some(ServerMsg::Status(info)) => Ok(info),
        Some(ServerMsg::Error { message }) => Err(Error::other(message)),
        Some(_) => Err(Error::new(
            ErrorKind::InvalidData,
            "unexpected daemon status response",
        )),
        None => Err(Error::new(
            ErrorKind::UnexpectedEof,
            "daemon status response lost",
        )),
    }
}

/// iOS channel management operation (settings window / CLI): runs in the daemon, which owns the
/// gateway. Starts the daemon when it is not running.
pub async fn ios_op(op: crate::ipc::IosOp) -> Result<crate::ipc::IosResult, String> {
    ensure_running().await.map_err(|e| e.to_string())?;
    let (mut reader, mut writer) = connect_split().await.map_err(|e| e.to_string())?;
    ios_exchange(&mut reader, &mut writer, op).await
}

/// [`ios_op`] for a read that must not leave a daemon behind (the iOS setup guide): `Ok(None)`
/// when no daemon is running, instead of starting one.
pub async fn ios_op_if_running(
    op: crate::ipc::IosOp,
) -> Result<Option<crate::ipc::IosResult>, String> {
    let (mut reader, mut writer) = match connect_split().await {
        Ok(connection) => connection,
        Err(error) if diagnostics::is_not_running(&error) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    // A daemon that accepts the connection and then says nothing must not hold the caller.
    match tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        ios_exchange(&mut reader, &mut writer, op),
    )
    .await
    {
        Ok(result) => result.map(Some),
        Err(_) => Err("the daemon did not answer in time".to_string()),
    }
}

/// One Hello plus one iOS operation over an open connection.
async fn ios_exchange<R, W>(
    reader: &mut R,
    writer: &mut W,
    op: crate::ipc::IosOp,
) -> Result<crate::ipc::IosResult, String>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    ipc::write_msg(writer, &ClientMsg::Hello(hello()))
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) => {
                if op.mac_management() && ack.protocol_version != ipc::PROTOCOL_VERSION {
                    return Err("desktop protocol mismatch".into());
                }
                if ack.status == HelloStatus::Ok {
                    break;
                }
                return Err("daemon is restarting".to_string());
            }
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
    ipc::write_msg(writer, &ClientMsg::Ios { op })
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(reader).await {
            Ok(Some(ServerMsg::Ios { result })) => return Ok(result),
            Ok(Some(ServerMsg::Error { message })) => return Err(message),
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
}

/// 权限授权管理面板操作（设置进程 → daemon，spec codex-permission-remember §6.3）。
/// 面板打开时才调用；daemon 未运行则拉起（store 的读写都必须经 daemon）。
pub async fn permission_rules_op(
    op: crate::ipc::PermissionRulesOp,
) -> Result<crate::ipc::PermissionRulesResult, String> {
    ensure_running().await.map_err(|e| e.to_string())?;
    let (mut reader, mut writer) = connect_split().await.map_err(|e| e.to_string())?;
    ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) => {
                if ack.status == HelloStatus::Ok {
                    break;
                }
                return Err("daemon is restarting".to_string());
            }
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
    ipc::write_msg(&mut writer, &ClientMsg::PermissionRules { op })
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::PermissionRules { result })) => return Ok(result),
            Ok(Some(ServerMsg::Error { message })) => return Err(message),
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
}

/// Away mode operation (popup banner, tray, settings window, CLI): the state lives in the daemon,
/// which answers with the state after the operation. Starts the daemon when it is not running.
pub async fn away_op(
    op: crate::daemon::away::AwayOp,
) -> Result<crate::daemon::away::AwaySnapshot, String> {
    ensure_running().await.map_err(|e| e.to_string())?;
    let (mut reader, mut writer) = connect_split().await.map_err(|e| e.to_string())?;
    ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) => {
                if ack.status == HelloStatus::Ok {
                    break;
                }
                return Err("daemon is restarting".to_string());
            }
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
    ipc::write_msg(&mut writer, &ClientMsg::Away { op })
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::Away { snapshot })) => return Ok(snapshot),
            Ok(Some(ServerMsg::Error { message })) => return Err(message),
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
}

/// Request a lossless reload of the currently connected Popup Host (preserving open drafts).
/// Does not start the daemon when it is not running.
pub async fn reload_popup_host(
    force: bool,
) -> Result<crate::daemon::popup_inbox::ReloadOutcome, String> {
    let (mut reader, mut writer) = connect_split()
        .await
        .map_err(|_| "daemon is not running".to_string())?;
    let op = crate::daemon::recovery::ClientOperation::PopupHostReload { force };
    let msg = ClientMsg::Recover {
        version: crate::daemon::recovery::VERSION,
        operation: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    ipc::write_msg(&mut writer, &msg)
        .await
        .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::Recovery {
                version: crate::daemon::recovery::VERSION,
                event,
            })) => match serde_json::from_value::<crate::daemon::recovery::Event>(event) {
                Ok(crate::daemon::recovery::Event::HostReloadResult {
                    status,
                    message,
                    pending_count,
                }) => {
                    return Ok(crate::daemon::popup_inbox::ReloadOutcome {
                        status,
                        message,
                        pending_count,
                    });
                }
                Ok(crate::daemon::recovery::Event::Unavailable) => {
                    return Err("daemon does not support popup reload".to_string());
                }
                _ => continue,
            },
            Ok(Some(ServerMsg::Error { message })) => return Err(message),
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
}

/// Apply an away-mode operation across a negotiated v7 target scope (`Local`, `Host`, `AllOnline`,
/// and `AllAway` for ending away mode on this Mac and every Mac heard as away).
pub async fn target_away_op(
    scope: ipc::AwayScope,
    operation: crate::daemon::away::AwayOp,
) -> Result<std::collections::BTreeMap<String, ipc::AwayResult>, String> {
    ensure_running().await.map_err(|e| e.to_string())?;
    let (mut reader, mut writer) = connect_split().await.map_err(|e| e.to_string())?;
    ipc::write_msg(
        &mut writer,
        &ClientMsg::DesktopHello {
            protocol_version: ipc::PROTOCOL_VERSION,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) => {
                if ack.status == HelloStatus::Ok && ack.protocol_version == ipc::PROTOCOL_VERSION {
                    break;
                }
                return Err("the daemon requires a different desktop protocol".to_string());
            }
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
    let op_id = uuid::Uuid::new_v4().to_string();
    ipc::write_msg(
        &mut writer,
        &ClientMsg::DesktopV7(Box::new(ipc::DesktopOp::TargetAway {
            scope,
            op_id: op_id.clone(),
            operation,
        })),
    )
    .await
    .map_err(|e| e.to_string())?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::DesktopV7(event))) => match *event {
                ipc::DesktopEvent::TargetAwayResult {
                    op_id: id,
                    results_by_host,
                } if id == op_id => return Ok(results_by_host),
                ipc::DesktopEvent::OperationError {
                    op_id: id, error, ..
                } if id == op_id => return Err(error),
                _ => continue,
            },
            Ok(Some(ServerMsg::Error { message })) => return Err(message),
            Ok(Some(_)) => continue,
            _ => return Err("daemon connection lost".to_string()),
        }
    }
}

/// Tell an already-running daemon to reload the persisted update snapshot. This is best-effort and
/// deliberately does not start the daemon merely because Settings or the tray checked for updates.
pub async fn notify_update_state_changed() {
    let Ok((_reader, mut writer)) = connect_split().await else {
        return;
    };
    let _ = ipc::write_msg(&mut writer, &ClientMsg::RefreshUpdateState).await;
}

/// Notify an already-running daemon that an in-app update replaced the on-disk binary.
///
/// First reload the persisted update snapshot so open popups and tray subscribers see `pending`,
/// then send a normal Hello. The Hello makes the daemon compare its startup fingerprint with the
/// new on-disk image immediately: it drains when requests are active and exits at once otherwise.
/// Unlike [`ensure_running`], this deliberately does not start a daemon that is currently stopped.
pub async fn notify_update_applied() {
    notify_update_state_changed().await;
    let _ = hello_status().await;
}

/// GUI 启动新任务后把活跃槽切到 popup（spec gui-agent-task-launch G11）。best-effort、不拉起
/// daemon：daemon 在跑经 IPC 切（含旧渠道反激活回执 / auto-end-watch）；未运行则直接写
/// `auto-channel.json`（daemon 启动时 `load_active` 读回）。
pub async fn activate_popup_slot() {
    match connect_split().await {
        Ok((_reader, mut writer)) => {
            if ipc::write_msg(&mut writer, &ClientMsg::ActivatePopupSlot)
                .await
                .is_err()
            {
                crate::autochannel::save_active(Some("popup"));
            }
        }
        Err(_) => crate::autochannel::save_active(Some("popup")),
    }
}

/// Register a GUI-created launch with an already-running daemon. Fork sources necessarily came
/// from that daemon, so failure simply means lineage correlation will be unavailable.
pub async fn register_launch(record: &crate::integrations::agent_launch::LaunchRecord) {
    let source_session_id = match &record.launch_mode {
        crate::integrations::agent_launch::LaunchMode::New => None,
        crate::integrations::agent_launch::LaunchMode::Fork { source_session_id } => {
            Some(source_session_id.clone())
        }
    };
    if let Ok((_reader, mut writer)) = connect_split().await {
        let _ = ipc::write_msg(
            &mut writer,
            &ClientMsg::RegisterLaunch {
                id: record.id.clone(),
                kind: record.kind,
                cwd: record.cwd.clone(),
                task_sha256: record.task_sha256.clone(),
                source_session_id,
            },
        )
        .await;
    }
}

pub async fn cancel_launch(id: String) {
    if let Ok((_reader, mut writer)) = connect_split().await {
        let _ = ipc::write_msg(&mut writer, &ClientMsg::CancelLaunch { id }).await;
    }
}

/// 请求停止（force=false 为 graceful：有在途请求时 Daemon 排空后退出）；
/// 收到 Stopping 回应返回 true，未运行（或 [`HANDSHAKE_TIMEOUT`] 内无应答）返回 false。
///
/// The daemon acknowledges before it drains, so the acknowledgement is as quick as a Status reply.
/// Bounding it keeps `daemon restart` usable on a daemon that is wedged: it falls through to
/// `ensure_running`, which replaces a daemon that does not answer.
pub async fn request_stop(force: bool) -> bool {
    within(HANDSHAKE_TIMEOUT, "Stop", async {
        let (mut reader, mut writer) = connect_split().await?;
        ipc::write_msg(&mut writer, &ClientMsg::Stop { force }).await?;
        Ok(matches!(
            ipc::read_msg::<_, ServerMsg>(&mut reader).await,
            Ok(Some(ServerMsg::Stopping))
        ))
    })
    .await
    .unwrap_or(false)
}

/// Poll until the daemon instance that is running *now* is gone, or `max` elapses.
///
/// "Gone" means nothing answers on the socket **or a different pid answers**. A replacement
/// daemon is routinely spawned within a few hundred milliseconds of the old one exiting (agent
/// hooks, the GUI Host and other waiting CLIs all call [`ensure_running`]), so a loop that only
/// tests connectivity can miss the transition entirely and keep waiting on a healthy successor.
pub async fn wait_until_down(max: Duration) {
    let start = Instant::now();
    let Some(initial) = request_status().await else {
        return;
    };
    while start.elapsed() < max {
        if instance_gone(initial.pid).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether the daemon instance `pid` is gone: nothing accepts on the endpoint, or a different
/// instance answers `Status`. An endpoint that still accepts but stays silent belongs to an
/// instance in its shutdown sequence (listener bound, `daemon.lock` held), so it is *not* gone
/// yet; starting a successor at that moment would only lose the single-instance lock.
async fn instance_gone(pid: u32) -> bool {
    match request_status().await {
        Some(info) => info.pid != pid,
        None => transport::connect().await.is_err(),
    }
}

/// Wait out a draining daemon so the caller can submit to its successor.
///
/// Returns once the draining instance is gone or replaced: `Status` stops answering, answers
/// with a different pid, or no longer reports `draining`. Connectivity alone is not a usable
/// exit signal (see [`wait_until_down`]); a CLI that only tested `connect()` was observed
/// polling a healthy replacement daemon for days, and its question never popped up.
///
/// Prints a stderr hint immediately and then every 30s: the number of in-flight requests on the
/// *draining* daemon (pid-matched, so a busy successor is never mistaken for it), a note that
/// the question pops up automatically once they are answered, and the force-switch escape hatch.
/// `Status` deliberately carries no Hello, so polling never triggers a stale-binary check.
async fn wait_for_drain() {
    let Some(initial) = request_status().await else {
        return; // Already gone.
    };
    if !initial.draining {
        return; // A fresh daemon already took over the socket.
    }
    let mut latest = initial.active_requests;
    let mut last_hint: Option<Instant> = None;
    loop {
        if last_hint.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            eprintln!(
                "askhuman: daemon is draining ({} active request(s) left); this question will pop up automatically once they are answered (run 'AskHuman daemon restart --force' to switch now, interrupting them)",
                latest
            );
            last_hint = Some(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        match request_status().await {
            Some(info) if info.pid != initial.pid || !info.draining => return, // Replaced.
            Some(info) => latest = info.active_requests,
            // Silent but still accepting: the old instance is in its shutdown sequence.
            None if transport::connect().await.is_err() => return,
            None => {}
        }
    }
}

/// 请求 Daemon 执行「自动识别 userId/open_id」（Q6）。
///
/// 返回语义（供设置进程决定是否回退到进程内临时连接）：
/// - `None`：**无法接通 Daemon**（自启失败 / 握手失败）→ 调用方可回退进程内识别。
/// - `Some(Ok(id))`：识别成功。
/// - `Some(Err(msg))`：Daemon 已执行识别但失败（超时 / 断连）→ 调用方**不应**回退（避免再开冲突连接）。
pub async fn request_detect(req: DetectRequest) -> Option<Result<String, String>> {
    if ensure_running().await.is_err() {
        return None;
    }
    let (mut reader, mut writer) = connect_split().await.ok()?;
    if ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
        .await
        .is_err()
    {
        return None;
    }
    match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
        Ok(Some(ServerMsg::HelloAck(ack))) if ack.status == HelloStatus::Ok => {}
        // 换新中或握手异常：视作暂不可接通，让调用方回退。
        _ => return None,
    }
    // 握手 OK 后发 Detect；此后的失败都视作「Daemon 已接管」的结果，不再回退。
    if ipc::write_msg(&mut writer, &ClientMsg::Detect(req))
        .await
        .is_err()
    {
        return Some(Err("failed to send detect request".to_string()));
    }
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::Detected { id })) => return Some(Ok(id)),
            Ok(Some(ServerMsg::Error { message })) => return Some(Err(message)),
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return Some(Err("daemon connection lost".to_string())),
        }
    }
}

/// 生命周期事件上报（reporter 用，spec D20）：确保 daemon 在跑（拿不到也尽力直连），
/// 发一条 `AgentEvent` 即走。全程 best-effort，任何失败静默——hook 不能因追踪而拖慢/报错。
pub fn report_agent_event(msg: ClientMsg) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(async {
        // 即便 daemon 在排空（WouldBlock）也继续尝试直连：control_loop 不依赖 Hello 即可处理 AgentEvent，
        // 排空中的 daemon 退出前会持久化、由新 daemon 重载。
        if !background_peer_ready().await {
            return;
        }
        if let Ok((mut reader, mut writer)) = connect_split().await {
            if !accepts_observation(&mut reader, &mut writer, &msg).await {
                return;
            }
            let _ = ipc::write_msg(&mut writer, &msg).await;
        }
    });
}

/// Old peers can decode additive metadata but would misreport interrupted turns as completed.
async fn accepts_observation(
    reader: &mut Reader,
    writer: &mut OwnedWriteHalf,
    msg: &ClientMsg,
) -> bool {
    if !matches!(
        msg,
        ClientMsg::AgentEvent {
            observation: Some(_),
            ..
        }
    ) {
        return true;
    }
    let handshake = async {
        ipc::write_msg(writer, &ClientMsg::Hello(hello()))
            .await
            .ok()?;
        match ipc::read_msg::<_, ServerMsg>(reader).await.ok()?? {
            ServerMsg::HelloAck(ack) => {
                Some(ack.status == HelloStatus::Ok && ack.agent_lifecycle_version >= 1)
            }
            _ => None,
        }
    };
    tokio::time::timeout(Duration::from_millis(500), handshake)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// Poll an existing daemon without waking it; idle peers do not keep the daemon alive.
pub fn agent_control_request(
    session_id: String,
    signal: crate::agents::control::ControlSignal,
) -> Option<crate::agents::control::ControlReply> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let msg = ClientMsg::AgentEvent {
        agent: "pi".into(),
        event: "control".into(),
        session_id,
        pid: None,
        hint_pid: crate::agents::detect::parent_pid(std::process::id()),
        cwd: None,
        transcript_path: None,
        launch_id: None,
        prompt_sha256: None,
        ts: 0,
        tool: None,
        interject_poll: false,
        failed: false,
        observation: Some(Box::new(crate::agents::result::Observation {
            control: Some(Box::new(signal)),
            ..Default::default()
        })),
        stop_gate: false,
        title: None,
        clear_title: false,
        session_candidate: None,
        mcp_codex_result: false,
    };
    rt.block_on(async {
        let (mut reader, mut writer) = connect_split().await.ok()?;
        if !accepts_observation(&mut reader, &mut writer, &msg).await {
            return None;
        }
        ipc::write_msg(&mut writer, &msg).await.ok()?;
        match tokio::time::timeout(
            Duration::from_secs(2),
            ipc::read_msg::<_, ServerMsg>(&mut reader),
        )
        .await
        .ok()?
        .ok()??
        {
            ServerMsg::InterjectDecision { control, .. } => control.map(|reply| *reply),
            _ => None,
        }
    })
}

/// Result of a best-effort `agents title` request to an already-running daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetSessionTitleOutcome {
    /// Daemon handled the request and returned a concise status string (e.g. `updated ...`).
    Handled(String),
    /// Daemon is not running (not started on purpose).
    DaemonNotRunning,
    /// Connecting to the daemon IPC socket was blocked by permissions or a sandbox.
    PermissionDenied(String),
    /// Connected to a daemon that did not answer (e.g. older build ignoring `set-title`).
    UnsupportedOrSilent,
}

/// Send an explicit session title update (or clear) to an already-running daemon.
/// Never spawns a stopped daemon and never keeps an idle daemon alive.
pub fn set_session_title(
    caller: &crate::agents::title_sync::Caller,
    native_result: Option<crate::agents::title_sync::NativeTitleResult>,
    title: Option<String>,
) -> SetSessionTitleOutcome {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return SetSessionTitleOutcome::DaemonNotRunning;
    };
    // Preserve the normal IPC allowance even if the transcript search needs its entire budget.
    let mut reply_timeout = Duration::from_millis(500);
    if title.is_some() && matches!(caller.agent_kind.as_deref(), Some("claude" | "pi")) {
        reply_timeout += crate::agents::title::RENAME_LOOKUP_BUDGET;
    }
    let msg = ClientMsg::AgentEvent {
        agent: caller.agent_kind.clone().unwrap_or_default(),
        event: native_result
            .map_or("set-title", |result| result.event())
            .into(),
        session_id: caller.session_id.clone().unwrap_or_default(),
        pid: None,
        hint_pid: caller.hint_pid,
        cwd: None,
        transcript_path: None,
        launch_id: None,
        prompt_sha256: None,
        ts: 0,
        tool: None,
        interject_poll: false,
        failed: false,
        observation: None,
        stop_gate: false,
        clear_title: title.is_none(),
        title,
        session_candidate: caller.session_candidate.clone(),
        mcp_codex_result: caller.mcp_codex_result,
    };
    rt.block_on(async {
        use tokio::io::AsyncWriteExt;
        let (mut reader, mut writer) = match connect_split().await {
            Ok(pair) => pair,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return SetSessionTitleOutcome::PermissionDenied(diagnostics::error_detail(
                    &error,
                    crate::i18n::Lang::En,
                ));
            }
            Err(_) => return SetSessionTitleOutcome::DaemonNotRunning,
        };
        if ipc::write_msg(&mut writer, &msg).await.is_err() {
            return SetSessionTitleOutcome::DaemonNotRunning;
        }
        // Close write half so older daemons that ignore `set-title` see EOF immediately.
        let _ = writer.shutdown().await;
        match tokio::time::timeout(reply_timeout, ipc::read_msg::<_, ServerMsg>(&mut reader)).await
        {
            Ok(Ok(Some(ServerMsg::Final { stdout, .. }))) => {
                SetSessionTitleOutcome::Handled(stdout)
            }
            _ => SetSessionTitleOutcome::UnsupportedOrSilent,
        }
    })
}

/// Best-effort side-channel pending report from the short-lived recovery hook.
pub fn report_side_channel_pending(msg: ClientMsg) {
    report_agent_event(msg);
}

/// Register the long-lived MCP process before exposing its tools to the client.
pub async fn register_mcp_instance(
    mcp_instance_id: String,
    project: String,
    server_pid: u32,
    parent_pid_hint: Option<u32>,
) {
    if !background_peer_ready().await {
        return;
    }
    if let Ok((_, mut writer)) = connect_split().await {
        let _ = ipc::write_msg(
            &mut writer,
            &ClientMsg::McpInstanceRegister {
                mcp_instance_id,
                project,
                server_pid,
                parent_pid_hint,
            },
        )
        .await;
    }
}

/// Claim a unique hook candidate of a side-channel agent (Grok, DeepSeek Harness). A short
/// bounded retry covers hook/handler scheduling. The kind defaults to Grok for a daemon that
/// predates the DeepSeek Harness integration.
pub async fn claim_side_channel_binding(
    mcp_instance_id: String,
    project: String,
    tool_name: String,
    arguments_sha256: String,
    server_pid: u32,
) -> Option<(String, String)> {
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let Ok((mut reader, mut writer)) = connect_split().await else {
            continue;
        };
        if ipc::write_msg(
            &mut writer,
            &ClientMsg::GrokBindingClaim {
                mcp_instance_id: mcp_instance_id.clone(),
                project: project.clone(),
                tool_name: tool_name.clone(),
                arguments_sha256: arguments_sha256.clone(),
                server_pid,
            },
        )
        .await
        .is_err()
        {
            continue;
        }
        let response = tokio::time::timeout(
            Duration::from_millis(100),
            ipc::read_msg::<_, ServerMsg>(&mut reader),
        )
        .await;
        if let Ok(Ok(Some(ServerMsg::GrokBindingClaim {
            agent_session_id: Some(session_id),
            agent_kind,
        }))) = response
        {
            return Some((agent_kind.unwrap_or_else(|| "grok".into()), session_id));
        }
    }
    None
}

/// 插话轮询产物（hook 侧视角，spec agent-interject D3/D4）。
#[derive(Debug, PartialEq, Eq)]
pub enum InterjectPollOutcome {
    /// 放行（无消息 / composer 取消 / daemon 不可达 / 旧 daemon 无回帧 / 任何失败）。
    Allow,
    /// deny + 用户插话消息（hook 侧按家族输出 deny JSON）。
    Deny(Vec<crate::models::Interjection>),
}

/// 首帧读取超时：旧 daemon 不认识 `interject_poll`、不会回帧，超时即放行（fail-open），
/// 插话绝不拖慢正常工具调用（spec agent-interject D4）。
const INTERJECT_FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(300);

/// 带插话轮询的生命周期上报（PreToolUse 专用，spec agent-interject D4）：与 `report_agent_event`
/// 同一连接语义，但发送后读回裁决帧——首帧 300ms 超时放行；`hold` 则无限期等二帧
/// （composer 打开中，等待受 hook 自身 timeout=86400 兜底）。全程 best-effort，失败＝放行。
pub fn report_agent_event_with_poll(msg: ClientMsg) -> InterjectPollOutcome {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return InterjectPollOutcome::Allow;
    };
    rt.block_on(async {
        if !background_peer_ready().await {
            return InterjectPollOutcome::Allow;
        }
        let Ok((mut reader, mut writer)) = connect_split().await else {
            return InterjectPollOutcome::Allow;
        };
        if !accepts_observation(&mut reader, &mut writer, &msg).await {
            return InterjectPollOutcome::Allow;
        }
        if ipc::write_msg(&mut writer, &msg).await.is_err() {
            return InterjectPollOutcome::Allow;
        }
        interject_read_frames(&mut reader, INTERJECT_FIRST_FRAME_TIMEOUT).await
    })
}

/// What the daemon says about raising a Stop confirmation card (`AgentEvent.stop_gate`).
#[derive(Debug, PartialEq, Eq)]
pub enum StopGate {
    /// Ask the human now. `held` when the daemon made the hook wait first.
    Card { held: bool },
    /// Do not ask.
    Skip,
    /// No answer: an older daemon, none reachable, or a frame nobody expected.
    Unanswered,
}

/// The first answer to a gate query includes a look at the conversation's log, so it gets more
/// time than an interjection poll. A daemon that never answers costs this once per Stop.
const STOP_GATE_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(2);

/// Sends a Stop with `stop_gate` set and reads the daemon's answer. A `hold` is answered by a
/// second frame whenever the sub-agents the daemon is waiting for have finished, however long that
/// takes; the hook's own timeout is the limit.
pub fn report_stop_gate(msg: ClientMsg) -> StopGate {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return StopGate::Unanswered;
    };
    rt.block_on(async {
        if !background_peer_ready().await {
            return StopGate::Unanswered;
        }
        let Ok((mut reader, mut writer)) = connect_split().await else {
            return StopGate::Unanswered;
        };
        if !accepts_observation(&mut reader, &mut writer, &msg).await {
            return StopGate::Unanswered;
        }
        if ipc::write_msg(&mut writer, &msg).await.is_err() {
            return StopGate::Unanswered;
        }
        stop_gate_frames(&mut reader, STOP_GATE_FIRST_FRAME_TIMEOUT).await
    })
}

/// The frames of a gate answer, apart from the transport so an in-memory stream can test it.
async fn stop_gate_frames<R>(reader: &mut R, first_timeout: Duration) -> StopGate
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use crate::ipc::InterjectAction;
    let first = match tokio::time::timeout(first_timeout, read_interject_decision(reader)).await {
        Ok(first) => first,
        Err(_) => return StopGate::Unanswered,
    };
    match first {
        Some((InterjectAction::None, _)) => StopGate::Card { held: false },
        Some((InterjectAction::Skip, _)) => StopGate::Skip,
        Some((InterjectAction::Hold, _)) => match read_interject_decision(reader).await {
            Some((InterjectAction::Release, _)) => StopGate::Card { held: true },
            _ => StopGate::Unanswered,
        },
        _ => StopGate::Unanswered,
    }
}

/// 裁决帧读取逻辑（与传输解耦，内存流可单测）：首帧带超时（none/message/hold），
/// hold 后二帧不限时（message/release）。忽略穿插的其它帧；EOF/解析错误＝放行。
async fn interject_read_frames<R>(reader: &mut R, first_timeout: Duration) -> InterjectPollOutcome
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use crate::ipc::InterjectAction;
    let first = match tokio::time::timeout(first_timeout, read_interject_decision(reader)).await {
        Ok(v) => v,
        Err(_) => return InterjectPollOutcome::Allow, // 超时：旧 daemon / 慢回帧 → 放行
    };
    match first {
        Some((InterjectAction::Message, entries)) => InterjectPollOutcome::Deny(entries),
        Some((InterjectAction::Hold, _)) => match read_interject_decision(reader).await {
            Some((InterjectAction::Message, entries)) => InterjectPollOutcome::Deny(entries),
            _ => InterjectPollOutcome::Allow, // release / EOF（daemon 退出等）→ 放行
        },
        _ => InterjectPollOutcome::Allow, // none / release / EOF / 意外帧
    }
}

/// 读到下一帧 `InterjectDecision`（跳过其它服务端消息）；EOF/错误返回 None。
async fn read_interject_decision<R>(
    reader: &mut R,
) -> Option<(
    crate::ipc::InterjectAction,
    Vec<crate::models::Interjection>,
)>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    loop {
        match ipc::read_msg::<_, ServerMsg>(reader).await {
            Ok(Some(ServerMsg::InterjectDecision {
                action,
                text,
                attachments,
                mut interjections,
                ..
            })) => {
                if action == crate::ipc::InterjectAction::Message && interjections.is_empty() {
                    interjections.push(crate::models::Interjection {
                        message: text,
                        attachments,
                        ..Default::default()
                    });
                }
                return Some((action, interjections));
            }
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return None,
        }
    }
}

/// 状态窗口手动把某 agent 置空闲（纠正漏 hook 卡「工作中」）：即发即走，best-effort。
pub fn force_agent_idle(session_id: String) {
    report_agent_event(ClientMsg::AgentForceIdle { session_id });
}

/// 查询某 session 的待送达插话全文、条目数与附件（控制台气泡，spec gui-agent-console C3）：
/// 一问一答。daemon 未运行时**不拉起**（无 daemon 即无待送达），连不上 / 超时 → 空状态。
pub async fn interject_peek(
    session_id: String,
) -> (String, usize, Vec<crate::models::FileAttachment>) {
    let query = async {
        let (mut reader, mut writer) = connect_split().await.ok()?;
        ipc::write_msg(&mut writer, &ClientMsg::InterjectQuery { session_id })
            .await
            .ok()?;
        loop {
            match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                Ok(Some(ServerMsg::InterjectState {
                    text,
                    entries,
                    attachments,
                })) => return Some((text, entries, attachments)),
                Ok(Some(_)) => continue,
                _ => return None,
            }
        }
    };
    tokio::time::timeout(Duration::from_millis(800), query)
        .await
        .ok()
        .flatten()
        .unwrap_or((String::new(), 0, Vec::new()))
}

/// 打开一条到 daemon 的连接（订阅状态窗口用，spec D20）：确保在跑后连接并拆分读写半。
pub async fn open_for_subscribe() -> std::io::Result<(Reader, OwnedWriteHalf)> {
    ensure_running().await?;
    connect_split().await
}

/// 取一次 agent 状态快照（headless `agents monitor` 用）：连接 → 握手 → 订阅 → 读首个
/// `AgentsState` 即返回（不持续监听）。daemon 不可达或异常返回 None。
pub async fn request_agents_snapshot() -> Option<serde_json::Value> {
    ensure_running().await.ok()?;
    agents_snapshot_once().await
}

/// 同上，但 daemon 未运行时**不拉起**（待办窗口项目候选用，spec todo-whats-next D9）：
/// 连不上 / 握手非 Ok / 超时直接返回 None，窗口照样可用。
///
/// Bounded by a short timeout so a wedged daemon or non-Ok HelloAck cannot keep the
/// Todos window spinner spinning forever (subscribe otherwise waits on AgentsState).
pub async fn agents_snapshot_if_running() -> Option<serde_json::Value> {
    tokio::time::timeout(Duration::from_millis(800), agents_snapshot_once())
        .await
        .unwrap_or_default()
}

async fn agents_snapshot_once() -> Option<serde_json::Value> {
    let (mut reader, mut writer) = connect_split().await.ok()?;
    ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
        .await
        .ok()?;
    // Wait for HelloAck; any non-Ok status (Draining / Restarting) aborts — do not spin.
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) => {
                if ack.status == HelloStatus::Ok {
                    break;
                }
                return None;
            }
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
    ipc::write_msg(&mut writer, &ClientMsg::AgentsSubscribe)
        .await
        .ok()?;
    loop {
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::AgentsState { agents, .. })) => return Some(agents),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

/// 瘦客户端 ask 入口：确保 Daemon 在运行 → 握手 → 提交任务 → 流式取回结果 → 按退出码退出（不返回）。
pub fn run_ask(task: crate::ipc::TaskRequest) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => std::process::exit(3),
    };
    std::process::exit(rt.block_on(run_ask_async(task)));
}

/// Run an internal Ask request and capture its rendered JSON instead of printing/exiting.
/// Used by the Stop hook; timeout/disconnect/non-success all fail open as `None`.
pub fn run_ask_capture(mut task: crate::ipc::TaskRequest, timeout: Duration) -> Option<String> {
    if let Err(error) = crate::development::verification::decorate_task(&mut task) {
        eprintln!("AskHuman: {error}");
        return None;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let info = task.message.development.clone();
    let result = runtime.block_on(async move {
        let final_result = tokio::time::timeout(timeout, run_ask_final_async(task, false))
            .await
            .ok()?;
        (final_result.exit_code == 0).then_some(final_result.stdout)
    });
    if let Some(info) = info.filter(|info| !info.relay) {
        match &result {
            Some(stdout) => {
                let _ = crate::development::verification::complete(&info, stdout, 0);
            }
            None => {
                let _ = crate::development::verification::interrupted(&info.worktree, &info.id);
            }
        }
    }
    result
}

/// Submit a structured permission confirmation. Every transport/protocol/fallback failure returns
/// `None` so the hook writes no decision and the agent keeps its native approval flow.
pub fn run_confirm(mut task: crate::ipc::ConfirmTask) -> Option<crate::models::ConfirmResult> {
    if let Err(error) = crate::development::verification::decorate_confirm(&mut task) {
        eprintln!("AskHuman: {error}");
        return None;
    }
    let info = task.development.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let result = runtime.block_on(async move {
        if task.development.is_none() && recovery::available_or_restore().await {
            return recovery::confirm(task).await;
        }
        if task.development.as_ref().is_some_and(|info| info.relay) {
            crate::development::relay::check_peer().await.ok()?;
        } else {
            ensure_running().await.ok()?;
        }
        if task.development.is_none() && recovery::available().await {
            return recovery::confirm(task).await;
        }
        let (mut reader, mut writer) = connect_split().await.ok()?;
        ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
            .await
            .ok()?;
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
            Ok(Some(ServerMsg::HelloAck(ack))) if ack.status == HelloStatus::Ok => {}
            _ => return None,
        }
        ipc::write_msg(&mut writer, &ClientMsg::SubmitConfirm(Box::new(task)))
            .await
            .ok()?;
        read_confirm_frames(&mut reader).await
    });
    if let Some(info) = info.filter(|info| !info.relay) {
        let stdout = result
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok())
            .unwrap_or_default();
        let _ = crate::development::verification::complete(
            &info,
            &stdout,
            if result.is_some() { 0 } else { 3 },
        );
    }
    result
}

async fn read_confirm_frames<R>(reader: &mut R) -> Option<crate::models::ConfirmResult>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    loop {
        match ipc::read_msg::<_, ServerMsg>(reader).await {
            Ok(Some(ServerMsg::ConfirmAccepted { .. })) => {}
            Ok(Some(ServerMsg::ConfirmFinal { result })) => return Some(result),
            Ok(Some(ServerMsg::ConfirmFallback { .. })) => return None,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return None,
        }
    }
}

struct AskFinal {
    stdout: String,
    exit_code: i32,
}

fn client_error(verbose: bool, message: &str) -> AskFinal {
    if verbose {
        eprintln!("{message}");
    }
    AskFinal {
        stdout: String::new(),
        exit_code: 3,
    }
}

fn daemon_start_error(verbose: bool, error: &Error) -> AskFinal {
    client_error(verbose, &diagnostics::start_failed(error))
}

async fn run_ask_async(task: crate::ipc::TaskRequest) -> i32 {
    let verification = task.message.development.clone();
    let result = if let Some(info) = verification.as_ref() {
        tokio::select! {
            result = run_ask_final_async(task, true) => result,
            _ = crate::development::verification::wait_for_executor_exit(info) => {
                let _ = crate::development::verification::interrupted(&info.worktree, &info.id);
                client_error(true, "Dev verification executor exited; no human answer was received")
            }
        }
    } else {
        run_ask_final_async(task, true).await
    };
    if let Some(info) = verification.filter(|info| !info.relay) {
        if let Err(error) =
            crate::development::verification::complete(&info, &result.stdout, result.exit_code)
        {
            eprintln!("AskHuman: cannot retain Dev verification result: {error}");
        }
    }
    if !result.stdout.is_empty() {
        println!("{}", result.stdout);
    }
    result.exit_code
}

async fn run_ask_final_async(task: crate::ipc::TaskRequest, verbose: bool) -> AskFinal {
    run_ask_observed(task, verbose, None).await
}

/// Dropping this future closes its submission connection and cancels its request.
pub(crate) async fn internal_ask(
    task: crate::ipc::TaskRequest,
    accepted: &std::sync::Mutex<Option<String>>,
) -> (String, i32) {
    let result = run_ask_observed(task, false, Some(accepted)).await;
    (result.stdout, result.exit_code)
}

async fn run_ask_observed(
    task: crate::ipc::TaskRequest,
    verbose: bool,
    accepted: Option<&std::sync::Mutex<Option<String>>>,
) -> AskFinal {
    use crate::ipc::ServerMsg;

    if recovery::ask_enabled(&task) && recovery::available_or_restore().await {
        return recovery::ask(task, verbose, accepted).await;
    }

    // 外层循环：撞上 Daemon 排空（draining）时无限等待其下线，然后重置重试预算重来。
    // 内层：提交前最多重试若干次，覆盖「自启就绪竞争」与「撞上 Daemon 换新」的瞬时失败。
    // 提交被受理后不再重试（避免重复弹窗）。
    'outer: loop {
        for _ in 0..3 {
            let relay = task
                .message
                .development
                .as_ref()
                .is_some_and(|info| info.relay);
            let readiness = if relay {
                crate::development::relay::check_peer()
                    .await
                    .map_err(Error::other)
            } else {
                ensure_running().await
            };
            match readiness {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait_for_drain().await;
                    continue 'outer;
                }
                Err(error) => {
                    return daemon_start_error(verbose, &error);
                }
            }
            if recovery::ask_enabled(&task) && recovery::available().await {
                return recovery::ask(task, verbose, accepted).await;
            }
            if task
                .message
                .development
                .as_ref()
                .is_some_and(|info| info.relay)
            {
                if let Err(error) = require_development_peer().await {
                    return client_error(verbose, &error.to_string());
                }
            }
            let Ok((mut reader, mut writer)) = connect_split().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            if ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
                .await
                .is_err()
            {
                continue;
            }
            match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                Ok(Some(ServerMsg::HelloAck(ack))) => match ack.status {
                    HelloStatus::Ok => {}
                    HelloStatus::Restarting => {
                        wait_until_down(Duration::from_secs(5)).await;
                        continue;
                    }
                    HelloStatus::Draining => {
                        wait_for_drain().await;
                        continue 'outer;
                    }
                },
                _ => continue,
            }
            // 提交任务。
            crate::perf::mark(&task.perf_id, "cli.submit");
            if ipc::write_msg(&mut writer, &ClientMsg::Submit(task.clone()))
                .await
                .is_err()
            {
                continue;
            }
            // 流式取回：Warn → stderr；Final → stdout + 退出码；中途断连 → 退出码 3（P4）。
            loop {
                match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                    Ok(Some(ServerMsg::Accepted { request_id })) => {
                        if let Some(accepted) = accepted {
                            *accepted.lock().unwrap() = Some(request_id);
                        }
                    }
                    // 排空闸门拒绝（只出现在 Accepted 之前）：等旧 Daemon 下线后重来。
                    Ok(Some(ServerMsg::Draining { .. })) => {
                        wait_for_drain().await;
                        continue 'outer;
                    }
                    Ok(Some(ServerMsg::Warn { text })) => {
                        if verbose {
                            eprintln!("{}", text);
                        }
                    }
                    Ok(Some(ServerMsg::Final { stdout, exit_code })) => {
                        return AskFinal { stdout, exit_code };
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        return client_error(verbose, "askhuman: daemon connection lost");
                    }
                }
            }
        }
        return client_error(verbose, "askhuman: could not reach daemon");
    }
}

/// Send a desktop operation through the daemon, the sole native IPC owner.
pub async fn codex_desktop(
    operation: crate::codex_desktop::Operation,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(ClientMsg::CodexDesktop { operation }, |msg| match msg {
        ServerMsg::CodexDesktop { result } => Some(result),
        _ => None,
    })
    .await
}

/// Create a task in Cursor Desktop's Agents window through the daemon.
pub async fn cursor_desktop(
    operation: crate::cursor_desktop::Operation,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(ClientMsg::CursorDesktop { operation }, |msg| match msg {
        ServerMsg::CursorDesktop { result } => Some(result),
        _ => None,
    })
    .await
}

/// Ask the daemon to manage the sidecars AskHuman keeps for the Antigravity App.
pub async fn antigravity_desktop(
    operation: crate::antigravity_desktop::Operation,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(
        ClientMsg::AntigravityDesktop { operation },
        |msg| match msg {
            ServerMsg::AntigravityDesktop { result } => Some(result),
            _ => None,
        },
    )
    .await
}

/// Ask the daemon, which holds the connections of the DeepSeek Harness hosts, to create a task on
/// one or to list what one offers.
pub async fn dsh_operation(
    operation: crate::dsh_host::Operation,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(ClientMsg::DshOperation { operation }, |msg| match msg {
        ServerMsg::DshOperation { result } => Some(result),
        _ => None,
    })
    .await
}

/// Send a message typed in the Agents console straight to a chat that is not working. `Err` means
/// the daemon's answer did not arrive, so the message may or may not have been sent.
pub async fn agent_message(
    message: crate::agents::control::ConsoleMessage,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(ClientMsg::AgentMessage { message }, |msg| match msg {
        ServerMsg::AgentMessage { result } => Some(result),
        _ => None,
    })
    .await
}

/// Change the mark or the title of a session. The daemon owns both stores; its answer says what
/// the change came to (for a title, how far each layer got).
pub async fn session_edit(
    op: crate::agents::session_edit::Op,
) -> Result<serde_json::Value, String> {
    desktop_round_trip(ClientMsg::SessionEdit { op }, |msg| match msg {
        ServerMsg::SessionEdit { result } => Some(result),
        _ => None,
    })
    .await
}

/// Hand the daemon the mark the new-task form chose for a task that is about to start. The
/// daemon puts it on the session its Agent reports under `launch_id`.
pub async fn arm_launch_mark(
    kind: crate::agents::AgentKind,
    launch_id: &str,
    mark: crate::agents::session_marks::Mark,
) -> Result<(), String> {
    session_edit(crate::agents::session_edit::Op::ArmLaunchMark {
        agent: kind,
        launch_id: launch_id.to_string(),
        mark,
    })
    .await
    .map(|_| ())
}

/// One request and its single answer on a fresh connection to the daemon.
async fn desktop_round_trip(
    request: ClientMsg,
    answer: impl FnOnce(ServerMsg) -> Option<Result<serde_json::Value, String>>,
) -> Result<serde_json::Value, String> {
    let (mut reader, mut writer) = open_for_subscribe().await.map_err(|e| e.to_string())?;
    ipc::write_msg(&mut writer, &ClientMsg::Hello(hello()))
        .await
        .map_err(|e| e.to_string())?;
    if !matches!(ipc::read_msg::<_,ServerMsg>(&mut reader).await, Ok(Some(ServerMsg::HelloAck(ack))) if ack.status == HelloStatus::Ok)
    {
        return Err("Daemon is restarting".into());
    }
    ipc::write_msg(&mut writer, &request)
        .await
        .map_err(|e| e.to_string())?;
    match ipc::read_msg::<_, ServerMsg>(&mut reader)
        .await
        .map_err(|e| e.to_string())?
        .and_then(answer)
    {
        Some(result) => result,
        None => {
            Err("Desktop operation response lost. Check the original chat before retrying.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::InterjectAction;
    use tokio::io::BufReader;

    #[test]
    fn development_clients_require_both_capability_and_exact_daemon_identity() {
        let mut status:StatusInfo=serde_json::from_value(serde_json::json!({"pid":1,"version":"old","protocolVersion":4,"uptimeSecs":0,"socket":"local","activeRequests":0})).unwrap();
        let expected = crate::daemon::lifecycle::Fingerprint { size: 1, hash: 2 };
        assert!(!development_peer_matches(&status, expected));
        status.fingerprint = Some(expected);
        assert!(!development_peer_matches(&status, expected));
        status.development_verification_version = crate::development::CAPABILITY_VERSION;
        assert!(development_peer_matches(&status, expected));
        assert!(!development_peer_matches(
            &status,
            crate::daemon::lifecycle::Fingerprint { size: 1, hash: 3 }
        ));
        // Two unreadable binaries compare equal but identify nothing: not "this exact build".
        let unknown = crate::daemon::lifecycle::Fingerprint::UNKNOWN;
        status.fingerprint = Some(unknown);
        assert!(!development_peer_matches(&status, unknown));
    }

    #[test]
    fn daemon_start_failure_preserves_empty_stdout_and_exit_code_three() {
        let error = Error::new(ErrorKind::PermissionDenied, "cannot open daemon.log");
        let result = daemon_start_error(false, &error);
        assert!(result.stdout.is_empty());
        assert_eq!(result.exit_code, 3);
    }

    /// The peer end stays open and never writes: a daemon that accepted the connection and froze.
    #[tokio::test(start_paused = true)]
    async fn a_daemon_that_accepts_and_stays_silent_times_out_instead_of_hanging() {
        let (client, _silent_daemon) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(client);
        let mut read = BufReader::new(read);
        let started = tokio::time::Instant::now();

        let error = within(
            HANDSHAKE_TIMEOUT,
            "Hello",
            hello_over(&mut read, &mut write),
        )
        .await
        .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), HANDSHAKE_TIMEOUT);
        // Silent is not absent: `request_status_result` keeps `Ok(None)` for "nothing listens".
        assert!(!diagnostics::is_not_running(&error));
    }

    #[tokio::test(start_paused = true)]
    async fn a_prompt_answer_is_not_delayed_by_the_bound() {
        let (client, mut daemon) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(client);
        let mut read = BufReader::new(read);
        ipc::write_msg(
            &mut daemon,
            &ServerMsg::HelloAck(ipc::HelloAck {
                protocol_version: ipc::PROTOCOL_VERSION,
                daemon_version: "test".into(),
                status: HelloStatus::Restarting,
                agent_lifecycle_version: 1,
                reason: None,
            }),
        )
        .await
        .unwrap();
        let started = tokio::time::Instant::now();

        let status = within(
            HANDSHAKE_TIMEOUT,
            "Hello",
            hello_over(&mut read, &mut write),
        )
        .await
        .unwrap();

        assert_eq!(status, HelloStatus::Restarting);
        assert!(started.elapsed() < HANDSHAKE_TIMEOUT);
    }

    #[tokio::test]
    async fn an_unexpected_hello_reply_is_an_error_not_a_status() {
        for frame in [
            ServerMsg::Stopping,
            ServerMsg::Error {
                message: "no".into(),
            },
        ] {
            let (client, mut daemon) = tokio::io::duplex(4096);
            let (read, mut write) = tokio::io::split(client);
            ipc::write_msg(&mut daemon, &frame).await.unwrap();

            let error = hello_over(&mut BufReader::new(read), &mut write)
                .await
                .unwrap_err();

            assert_eq!(error.kind(), ErrorKind::InvalidData, "{frame:?}");
        }
        // A daemon that goes away without replying is an error too, whichever half notices.
        let (client, daemon) = tokio::io::duplex(4096);
        drop(daemon);
        let (read, mut write) = tokio::io::split(client);
        assert!(hello_over(&mut BufReader::new(read), &mut write)
            .await
            .is_err());
    }

    fn hello_ack(status: HelloStatus) -> ServerMsg {
        ServerMsg::HelloAck(ipc::HelloAck {
            protocol_version: ipc::PROTOCOL_VERSION,
            daemon_version: "test".into(),
            status,
            agent_lifecycle_version: 1,
            reason: None,
        })
    }

    /// What `ios_exchange` returns for the frames a daemon sends back, in order.
    async fn ios_exchange_over(frames: Vec<ServerMsg>) -> Result<crate::ipc::IosResult, String> {
        use tokio::io::AsyncWriteExt;

        let (client, daemon) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(client);
        // The daemon keeps its read half, so the client can still send what it sends.
        let (_daemon_read, mut daemon_write) = tokio::io::split(daemon);
        for frame in frames {
            ipc::write_msg(&mut daemon_write, &frame).await.unwrap();
        }
        // Ending the daemon's output makes a missing frame an error instead of a hang.
        daemon_write.shutdown().await.unwrap();
        ios_exchange(
            &mut BufReader::new(read),
            &mut write,
            crate::ipc::IosOp::State,
        )
        .await
    }

    #[tokio::test]
    async fn an_ios_operation_returns_what_the_daemon_answers_after_the_hello() {
        let result = ios_exchange_over(vec![
            hello_ack(HelloStatus::Ok),
            ServerMsg::Ios {
                result: crate::ipc::IosResult::State { state: None },
            },
        ])
        .await;
        assert!(matches!(
            result,
            Ok(crate::ipc::IosResult::State { state: None })
        ));
    }

    #[tokio::test]
    async fn an_ios_operation_fails_plainly_when_the_daemon_cannot_serve_it() {
        // Handing over to a new build: the daemon says so instead of answering.
        assert_eq!(
            ios_exchange_over(vec![hello_ack(HelloStatus::Restarting)])
                .await
                .unwrap_err(),
            "daemon is restarting"
        );
        // The daemon refuses the operation.
        assert_eq!(
            ios_exchange_over(vec![
                hello_ack(HelloStatus::Ok),
                ServerMsg::Error {
                    message: "no gateway".into(),
                },
            ])
            .await
            .unwrap_err(),
            "no gateway"
        );
        // It goes away before answering.
        assert_eq!(
            ios_exchange_over(vec![hello_ack(HelloStatus::Ok)])
                .await
                .unwrap_err(),
            "daemon connection lost"
        );
    }

    #[tokio::test]
    async fn status_response_errors_remain_errors() {
        for (frames, kind) in [
            (vec![], ErrorKind::UnexpectedEof),
            (vec![ServerMsg::Stopping], ErrorKind::InvalidData),
            (
                vec![ServerMsg::Error {
                    message: "status rejected".into(),
                }],
                ErrorKind::Other,
            ),
        ] {
            let (mut tx, rx) = tokio::io::duplex(4096);
            for frame in frames {
                ipc::write_msg(&mut tx, &frame).await.unwrap();
            }
            drop(tx);
            let error = read_status_response(&mut BufReader::new(rx))
                .await
                .unwrap_err();
            assert_eq!(error.kind(), kind);
            if kind == ErrorKind::Other {
                assert_eq!(error.to_string(), "status rejected");
            }
        }
    }

    async fn confirm_frames(frames: Vec<ServerMsg>) -> Option<crate::models::ConfirmResult> {
        let (mut tx, rx) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            for frame in frames {
                ipc::write_msg(&mut tx, &frame).await.unwrap();
            }
        });
        let mut reader = BufReader::new(rx);
        let result = read_confirm_frames(&mut reader).await;
        writer.await.unwrap();
        result
    }

    #[tokio::test]
    async fn confirm_final_is_returned_without_waiting_for_surface_cleanup() {
        let expected = crate::models::ConfirmResult {
            action_id: "approve_once".into(),
            comment: None,
            source_channel_id: "popup".into(),
        };
        let actual = confirm_frames(vec![
            ServerMsg::ConfirmAccepted {
                request_id: "r1".into(),
            },
            ServerMsg::ConfirmFinal {
                result: expected.clone(),
            },
        ])
        .await;
        assert_eq!(actual, Some(expected));
    }

    #[tokio::test]
    async fn confirm_fallback_and_disconnect_return_no_decision() {
        assert_eq!(
            confirm_frames(vec![ServerMsg::ConfirmFallback {
                reason: crate::models::ConfirmFallbackReason::NoAvailableChannel,
            }])
            .await,
            None
        );
        assert_eq!(confirm_frames(vec![]).await, None);
    }

    /// 假 daemon 帧序列 → 裁决逻辑（三态 + 超时 fail-open，spec agent-interject D4）。
    async fn run_frames(
        frames: Vec<ServerMsg>,
        close_after: bool,
        first_timeout: Duration,
    ) -> InterjectPollOutcome {
        let (mut tx, rx) = tokio::io::duplex(4096);
        let mut reader = BufReader::new(rx);
        let writer = tokio::spawn(async move {
            for f in frames {
                ipc::write_msg(&mut tx, &f).await.unwrap();
            }
            if !close_after {
                // 保持连接打开（模拟 daemon 挂着不回帧）。
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        let out = interject_read_frames(&mut reader, first_timeout).await;
        writer.abort();
        out
    }

    /// The same fake daemon for a Stop gate query.
    async fn gate_frames(
        actions: Vec<InterjectAction>,
        close_after: bool,
        first_timeout: Duration,
    ) -> StopGate {
        let (mut tx, rx) = tokio::io::duplex(4096);
        let mut reader = BufReader::new(rx);
        let writer = tokio::spawn(async move {
            for action in actions {
                let frame = ServerMsg::InterjectDecision {
                    control: None,
                    action,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                };
                ipc::write_msg(&mut tx, &frame).await.unwrap();
            }
            if !close_after {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        let out = stop_gate_frames(&mut reader, first_timeout).await;
        writer.abort();
        out
    }

    #[tokio::test]
    async fn a_stop_gate_answer_is_ask_skip_or_wait_then_ask() {
        let wait = Duration::from_millis(300);
        assert_eq!(
            gate_frames(vec![InterjectAction::None], true, wait).await,
            StopGate::Card { held: false }
        );
        assert_eq!(
            gate_frames(vec![InterjectAction::Skip], true, wait).await,
            StopGate::Skip
        );
        // A sub-agent is still running: the hook waits for the second frame, then asks.
        assert_eq!(
            gate_frames(
                vec![InterjectAction::Hold, InterjectAction::Release],
                true,
                wait
            )
            .await,
            StopGate::Card { held: true }
        );
    }

    #[tokio::test]
    async fn a_stop_gate_without_a_usable_answer_is_unanswered() {
        let wait = Duration::from_millis(50);
        // An older daemon sends nothing at all.
        assert_eq!(gate_frames(vec![], false, wait).await, StopGate::Unanswered);
        // The daemon went away while the hook was waiting.
        assert_eq!(
            gate_frames(vec![InterjectAction::Hold], true, wait).await,
            StopGate::Unanswered
        );
        // Frames meant for another question are not an answer.
        assert_eq!(
            gate_frames(vec![InterjectAction::Message], true, wait).await,
            StopGate::Unanswered
        );
        assert_eq!(
            gate_frames(
                vec![InterjectAction::Hold, InterjectAction::Message],
                true,
                wait
            )
            .await,
            StopGate::Unanswered
        );
    }

    #[tokio::test]
    async fn first_frame_none_allows() {
        let out = run_frames(
            vec![ServerMsg::InterjectDecision {
                control: None,
                action: InterjectAction::None,
                text: String::new(),
                attachments: Vec::new(),
                interjections: Vec::new(),
            }],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(out, InterjectPollOutcome::Allow);
    }

    #[tokio::test]
    async fn first_frame_message_denies() {
        let attachment = crate::models::FileAttachment {
            path: "/tmp/screenshot.png".into(),
            name: "screenshot.png".into(),
            size: 42,
            is_image: true,
        };
        let out = run_frames(
            vec![ServerMsg::InterjectDecision {
                control: None,
                action: InterjectAction::Message,
                text: "改用方案 B".into(),
                attachments: vec![attachment.clone()],
                interjections: Vec::new(),
            }],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(
            out,
            InterjectPollOutcome::Deny(vec![crate::models::Interjection {
                message: "改用方案 B".into(),
                attachments: vec![attachment],
                ..Default::default()
            }])
        );
    }

    #[tokio::test]
    async fn interject_hook_prefers_the_structured_entries_after_hold() {
        let entry = crate::models::Interjection {
            in_reply_to: Some("the Agent's note".into()),
            annotations: vec![crate::annotations::UserAnnotation {
                quote: "selected words".into(),
                note: "why?".into(),
            }],
            ..Default::default()
        };
        let outcome = run_frames(
            vec![
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Hold,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Message,
                    text: "legacy fallback".into(),
                    attachments: Vec::new(),
                    interjections: vec![entry.clone()],
                },
            ],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(outcome, InterjectPollOutcome::Deny(vec![entry]));
    }

    #[tokio::test]
    async fn hold_then_message_denies() {
        let out = run_frames(
            vec![
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Hold,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Message,
                    text: "停一下".into(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
            ],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(
            out,
            InterjectPollOutcome::Deny(vec![crate::models::Interjection {
                message: "停一下".into(),
                attachments: Vec::new(),
                ..Default::default()
            }])
        );
    }

    #[tokio::test]
    async fn hold_then_release_allows() {
        let out = run_frames(
            vec![
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Hold,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Release,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
            ],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(out, InterjectPollOutcome::Allow);
    }

    #[tokio::test]
    async fn hold_then_eof_allows() {
        // daemon 在 Hold 后退出（drain）：EOF → 放行。
        let out = run_frames(
            vec![ServerMsg::InterjectDecision {
                control: None,
                action: InterjectAction::Hold,
                text: String::new(),
                attachments: Vec::new(),
                interjections: Vec::new(),
            }],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(out, InterjectPollOutcome::Allow);
    }

    #[tokio::test]
    async fn no_reply_times_out_to_allow() {
        // 旧 daemon 不认识 interject_poll、不回帧：首帧超时 → 放行（fail-open）。
        let started = std::time::Instant::now();
        let out = run_frames(vec![], false, Duration::from_millis(100)).await;
        assert_eq!(out, InterjectPollOutcome::Allow);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn immediate_eof_allows() {
        // 连接被立即关闭（daemon 崩溃）→ 放行。
        let out = run_frames(vec![], true, Duration::from_millis(300)).await;
        assert_eq!(out, InterjectPollOutcome::Allow);
    }

    #[tokio::test]
    async fn interleaved_frames_are_skipped() {
        // 穿插其它服务端帧（如广播）不影响裁决读取。
        let out = run_frames(
            vec![
                ServerMsg::Warn {
                    text: "noise".into(),
                },
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Hold,
                    text: String::new(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
                ServerMsg::Warn {
                    text: "noise2".into(),
                },
                ServerMsg::InterjectDecision {
                    control: None,
                    action: InterjectAction::Message,
                    text: "msg".into(),
                    attachments: Vec::new(),
                    interjections: Vec::new(),
                },
            ],
            true,
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(
            out,
            InterjectPollOutcome::Deny(vec![crate::models::Interjection {
                message: "msg".into(),
                attachments: Vec::new(),
                ..Default::default()
            }])
        );
    }
}
