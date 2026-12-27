//! Cross-platform daemon runtime: state, accept loop, routing, channels, and lifecycle commands.
//! watch/select/inbound/subs/detect 的自由函数拆为子模块，经 glob 导入保持单一命名空间。

use super::ask_dedup;
use super::config_watch;
use super::lifecycle::{self, DaemonMeta, LockGuard};
use super::popup_focus::{PopupEffect, PopupFocusArbiter, ReadyMetadata};
use super::request::{self, InteractionEntry, RequestEntry, RequestRegistry};
use super::restart_guard;
use crate::agents::interject::QueueScope;
use crate::agents::registry::AgentRegistry;
use crate::agents::title_sync::{CodexTitleResult, NativeTitleResult};
use crate::agents::{AgentKind, LifecycleEvent};
use crate::app::confirm_coordinator::ConfirmOutcome;
use crate::app::RenderOutcome;
use crate::channels::dingding::DingTalkChannel;
use crate::channels::feishu::FeishuChannel;
use crate::channels::popup::GuiHelperPopupChannel;
use crate::channels::slack::SlackChannel;
use crate::channels::telegram::TelegramChannel;
use crate::channels::Channel;
use crate::client;
use crate::config::{AppConfig, ExperimentalConfig};
use crate::dingtalk::router::DdRouter;
use crate::display::has_display;
use crate::feishu::router::FsRouter;
use crate::i18n::Lang;
use crate::ipc::{
    self, transport, ClientMsg, ConfirmTask, DetectRequest, HelloAck, HelloStatus,
    PopupPresentation, ServerMsg, StatusInfo, TaskRequest,
};
use crate::models::{ChannelAction, ChannelResult, ConfirmFallbackReason};
use crate::slack::router::SlRouter;
use crate::telegram::router::TgRouter;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::BufReader;
use transport::Stream;

mod agent_control;
mod antigravity_link;
mod antigravity_tree;
mod away_ops;
mod collab;
mod conn_slot;
mod cursor_reports;
mod detect;
mod dsh_link;
mod failure_confirmation;
mod fork;
mod inbound;
mod inbox;
mod inherited;
mod ios;
mod ios_agents;
mod ios_history;
mod ios_marks;
mod ios_multiplex;
mod ios_tasks;
mod ios_todos;
mod live_update;
#[cfg(target_os = "macos")]
mod macos_gui;
pub(super) mod notes;
mod pi_link;
mod select;
mod session_edit;
mod subs;
mod task_launch;
mod todo;
pub(super) mod todo_questions;
mod watch;

use away_ops::*;
use conn_slot::Installed;
use detect::*;
use fork::*;
use inbound::*;
use inbox::*;
use ios::*;
use select::*;
use subs::*;
use todo::*;
use watch::*;

type Reader = Box<dyn tokio::io::AsyncBufRead + Unpin + Send>;
type Writer = Box<dyn tokio::io::AsyncWrite + Unpin + Send>;

/// 无活动且无连接持续此时长后自动退出。可用 `ASKHUMAN_DAEMON_IDLE_SECS` 覆盖（便于测试）。
const DEFAULT_IDLE_SECS: u64 = 300;

fn idle_timeout() -> Duration {
    let secs = std::env::var("ASKHUMAN_DAEMON_IDLE_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_IDLE_SECS);
    Duration::from_secs(secs)
}

struct IdleTimer {
    last_active: Instant,
    exiting: bool,
}

impl IdleTimer {
    fn new() -> Self {
        Self {
            last_active: Instant::now(),
            exiting: false,
        }
    }

    fn ready(&self, state: &ServerState, timeout: Duration) -> bool {
        !self.exiting
            && self.last_active.elapsed() >= timeout
            && state.active.load(Ordering::SeqCst) == 0
    }
}

/// Only the accept loop commits automatic exit, after serializing with
/// live updates. A pending replacement can be deferred or cancelled.
fn begin_idle_exit(state: &Arc<ServerState>, timeout: Duration) -> bool {
    if !idle_exit_due(state, timeout) {
        return false;
    }
    let intent = state.exit_intent.lock().unwrap();
    if *intent != super::handoff::Intent::Exit {
        return false;
    }
    // Never hold the admission or intent lock across registry or disk I/O.
    let Ok(mut idle) = state.idle.lock() else {
        return false;
    };
    if !idle.ready(state, timeout) {
        return false;
    }
    idle.exiting = true;
    state.closing.store(true, Ordering::SeqCst);
    true
}

/// Whether the daemon has been idle for `timeout` and should end itself (spec D18).
///
/// It is idle with no request in flight, no card of its own waiting for the person, no
/// status-window subscription and no Agent working. An idle Agent does not keep it up, and the
/// drain for a version update is handled apart by `begin_drain`. A `/watch` subscription keeps it
/// up as well, because its card has to refresh in place; the subscription ends with the Agent, so
/// the wait is bounded.
fn idle_exit_due(state: &Arc<ServerState>, timeout: Duration) -> bool {
    // A card the daemon holds for the person (a todo's question, a note, a report, an Agent's
    // failure) has no caller waiting, so `active_count` leaves it out: a replacement daemon takes
    // it over from its saved record. Nothing takes over when the daemon ends itself, and the card
    // would be gone from every screen until some command started the daemon again. Waiting for the
    // person is activity, and the idle wait starts once the last such card has gone.
    if state.registry.held_count() > 0 || state.popup_inbox.lock().unwrap().workspace_open {
        if let Ok(mut idle) = state.idle.lock() {
            idle.last_active = Instant::now();
        }
        return false;
    }
    let ready = state.active.load(Ordering::SeqCst) == 0
        && replacement_drain_ready(state)
        && state.agents.working_count() == 0
        && !has_agent_subs(state)
        && !state
            .watch
            .subs
            .lock()
            .unwrap()
            .iter()
            .any(|s| !s.rewatchable)
        // A phone watching an Agent live is the same kind of subscription.
        && ios_gateway(state).is_none_or(|gateway| {
            gateway.live_watch_count() == 0 && !gateway.has_active_peers_or_pending_pairing()
        });
    if !ready {
        return false;
    }
    state
        .idle
        .lock()
        .is_ok_and(|idle| idle.ready(state, timeout))
}

/// 「工作中」兜底超时秒数。默认 `WORKING_BACKSTOP_SECS`（30min），
/// 可用 `ASKHUMAN_WORKING_BACKSTOP_SECS` 覆盖（便于实测自愈，无需真等 30 分钟）。
fn working_backstop_secs() -> u64 {
    std::env::var("ASKHUMAN_WORKING_BACKSTOP_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(crate::agents::registry::WORKING_BACKSTOP_SECS)
}

fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn log(msg: &str) {
    let line = format!("[askhuman-daemon {}] {}\n", now_secs(), msg);
    #[cfg(windows)]
    if BACKGROUND_LOG_TO_FILE.load(Ordering::Relaxed) {
        use std::io::Write;

        let path = lifecycle::log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
        return;
    }
    eprint!("{line}");
}

#[cfg(windows)]
static BACKGROUND_LOG_TO_FILE: AtomicBool = AtomicBool::new(false);

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build current-thread runtime")
        .block_on(f)
}

pub fn dispatch(args: &[String]) -> i32 {
    const USAGE: &str = "Usage: AskHuman daemon <run|start|status|logs>\n       AskHuman daemon <stop|restart> [--force]";
    if crate::cli::help::subcommand_help_requested(args) {
        crate::cli::print_line(USAGE);
        return 0;
    }
    let force = args.iter().skip(1).any(|a| a == "--force");
    let background = cfg!(windows)
        && args.first().is_some_and(|arg| arg == "run")
        && args.iter().skip(1).any(|arg| arg == "--background");
    let wait_for_gui_handoff = cfg!(target_os = "macos")
        && args.first().is_some_and(|arg| arg == "run")
        && args
            .iter()
            .skip(1)
            .any(|arg| arg == "--wait-for-gui-handoff");
    if let Some(extra) = args.iter().skip(1).find(|arg| {
        !(arg.as_str() == "--force"
            || background && matches!(arg.as_str(), "--background" | "--wait-for-handoff")
            || wait_for_gui_handoff && arg.as_str() == "--wait-for-gui-handoff")
    }) {
        eprintln!("unknown daemon argument: {}", extra);
        return 1;
    }
    match args.first().map(|s| s.as_str()).unwrap_or("") {
        "run" => run_cmd(background, wait_for_gui_handoff),
        "start" => start_cmd(),
        "stop" => stop_cmd(force),
        "restart" => restart_cmd(force),
        "status" => status_cmd(),
        "logs" => logs_cmd(),
        "" => {
            eprintln!("{USAGE}");
            1
        }
        other => {
            eprintln!("unknown daemon subcommand: {}", other);
            eprintln!("{USAGE}");
            1
        }
    }
}

// —— run：前台运行 Daemon 主体 ——

fn run_cmd(background: bool, wait_for_gui_handoff: bool) -> i32 {
    #[cfg(unix)]
    if let Err(error) = lifecycle::restore_background_logging() {
        eprintln!("askhuman: could not restore daemon logging: {error}");
    }
    #[cfg(windows)]
    BACKGROUND_LOG_TO_FILE.store(background, Ordering::Relaxed);
    #[cfg(not(windows))]
    let _ = background;
    // Before this image has started a child of its own: what exists now is what the previous image
    // left behind across an in-place update, and has nobody to wait for it. The same table is
    // handed to every `serve` below, because a failed exec resumes this image with children it
    // started itself, which must not be mistaken for inherited ones.
    let inherited = inherited::Inherited::collect();
    let wait_for_handoff = wait_for_gui_handoff
        || cfg!(windows) && std::env::args().any(|arg| arg == "--wait-for-handoff");
    let deadline = Instant::now() + Duration::from_secs(30);
    let lock = loop {
        match lifecycle::acquire_lock() {
            Ok(Some(lock)) => break lock,
            Ok(None) if wait_for_handoff && Instant::now() < deadline => {
                #[cfg(windows)]
                if block_on(async {
                    tokio::time::timeout(Duration::from_millis(250), client::request_status())
                        .await
                        .ok()
                        .flatten()
                })
                .is_some_and(|s| {
                    !s.draining
                        && s.fingerprint
                            .is_some_and(|fp| fp.same_as(&lifecycle::current_fingerprint()))
                        && s.protocol_version == ipc::PROTOCOL_VERSION
                }) {
                    super::handoff::healthy(lifecycle::current_fingerprint());
                    return 0;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                log(if wait_for_gui_handoff {
                    "GUI launchd successor timed out waiting for the daemon lock"
                } else if wait_for_handoff {
                    "update handoff lock wait timed out"
                } else {
                    "another daemon is already running; exiting"
                });
                #[cfg(windows)]
                if wait_for_handoff {
                    super::handoff::timed_out();
                }
                return if wait_for_handoff { 1 } else { 0 };
            }
            Err(error) => {
                log(&format!("failed to acquire lock: {error}"));
                return 1;
            }
        }
    };
    // The daemon's environment is not a Terminal window's, and the phone only shows a one-line
    // reason when an Agent's CLI is not found: leave the details in daemon.log.
    crate::integrations::agent_launch::log_lookup_misses(true);
    // 复用 tauri 的全局（多线程）tokio 运行时，使各 Channel 的 `tauri::async_runtime::spawn`
    // 与 Daemon 自身的任务跑在同一运行时上（不初始化任何 GUI / AppKit）。
    // A failed exec resumes this image; the installation path may already name its replacement.
    let startup_fp = lifecycle::current_fingerprint();
    let instance_id = uuid::Uuid::new_v4().to_string();
    #[cfg_attr(windows, allow(unused_mut))]
    let mut first_serve = true;
    // Unix retries exec in this image; Windows returns after handing the lock to its child.
    #[cfg_attr(windows, allow(clippy::never_loop))]
    loop {
        super::recovery::set_handoff(false);
        let intent = Arc::new(Mutex::new(super::handoff::Intent::default()));
        let code = tauri::async_runtime::block_on(serve(
            &lock,
            intent.clone(),
            startup_fp,
            inherited.clone(),
            &instance_id,
            first_serve,
        ));
        #[cfg(unix)]
        {
            first_serve = false;
        }
        let intent = *intent.lock().unwrap();
        #[cfg(target_os = "macos")]
        if intent == super::handoff::Intent::MoveToGui {
            // The new job waits for the lock. If launchd rejects it, resume this daemon while
            // still owning the lock, so an intervening GUI error does not strand remote callers.
            match super::spawn::start_macos_gui_successor() {
                Ok(()) => {
                    log("Aqua launchd successor scheduled");
                    return code;
                }
                Err(error) => {
                    log(&format!(
                        "could not start Aqua successor; resuming headless daemon: {error}"
                    ));
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        if intent != super::handoff::Intent::ReplaceOwnBinary {
            return code;
        }
        prepare_recovery_for_replacement();
        let replacement = super::handoff::replace(&lock, background);
        #[cfg(unix)]
        if replacement != 0 {
            log("update executable could not start; recovering requests in the current daemon");
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        return replacement;
    }
}

/// If a drained replacement targets a v5 binary (`maxSchema == 5`), transactionally downgrade the
/// v6 recovery database under the daemon lock before launching the older binary.
fn prepare_recovery_for_replacement() {
    let Ok(target) = crate::executable::launch_path() else {
        return;
    };
    let mut command = std::process::Command::new(target);
    crate::development::clear_client_context(&mut command);
    let Ok(output) = command
        .arg("--recovery-capabilities")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let Ok(caps) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return;
    };
    if caps["maxSchema"].as_u64() == Some(5) {
        let db = crate::paths::config_dir().join("state/requests.sqlite3");
        if db.exists() {
            if let Err(error) = super::recovery::Store::downgrade_v6_to_v5(&db) {
                log(&format!(
                    "failed to downgrade recovery database for v5 replacement: {error}"
                ));
            } else {
                log("downgraded recovery database from schema 6 to 5 for v5 replacement");
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConfigFileStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
    #[cfg(unix)]
    ino: u64,
}

fn read_config_file_stamp() -> Option<ConfigFileStamp> {
    let meta = std::fs::metadata(crate::paths::config_file()).ok()?;
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    Some(ConfigFileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        ino,
    })
}

pub(super) struct ServerState {
    pub(super) activity_timeline: crate::agents::collab::timeline::ActivityTimelineStore,
    pending_spawns: Mutex<collab::PendingSpawns>,
    pub(super) collab_rate_limiter: Mutex<crate::agents::collab::policy::CollabRateLimiter>,
    pub(super) collab_audit: crate::agents::collab::audit::PeerAuditStore,
    pub(super) collab_supervision: crate::agents::collab::supervision::SupervisionStore,
    pub(super) collab_notify: Arc<tokio::sync::Notify>,
    startup_fp: lifecycle::Fingerprint,
    instance_id: String,
    /// Executable this daemon started from. Captured once: after an in-place update `current_exe()`
    /// may name a path that no longer exists (Linux `... (deleted)`).
    exe_path: String,
    /// Refusal to give way to clients on a different binary once two binaries keep swapping the
    /// daemon between them (`docs/specs/daemon-graceful-drain.md` §6).
    restart_hold: restart_guard::HoldState,
    started_at: u64,
    /// Connections and in-flight Feishu commands that prevent automatic idle exit.
    /// A listening IM channel alone contributes nothing to this count.
    active: AtomicUsize,
    idle: Mutex<IdleTimer>,
    shutdown: tokio::sync::Notify,
    /// 排空状态（graceful drain）：true 时拒绝新 Submit/Detect，在途请求服务到完结后退出。
    draining: AtomicBool,
    drain_watch_started: AtomicBool,
    drain_generation: std::sync::atomic::AtomicU64,
    idle_exit: AtomicBool,
    force_stop: AtomicBool,
    exit_intent: Mutex<super::handoff::Intent>,
    closing: AtomicBool,
    /// 活动请求登记表。
    registry: Arc<RequestRegistry>,
    remote: ios_multiplex::RemoteBridge,
    recovery: Option<Arc<live_update::Runtime>>,
    popup_announcement: Arc<live_update::PopupAnnouncement>,
    /// Cross-process popup focus owner and background cascade order.
    popup_focus: Mutex<PopupFocusArbiter>,
    popup_inbox: Mutex<super::popup_inbox::Host<InteractionEntry>>,
    /// Child processes the previous image left behind across a live update, which this image now
    /// waits for and can end (`inherited.rs`).
    inherited: Arc<inherited::Inherited>,
    /// 钉钉长连接 Router（惰性建连、常热复用；连接死亡后按需重连）。
    /// The router slots and the iOS gateway slot never make a reader wait for a connect (see
    /// `conn_slot`).
    dd_router: conn_slot::ConnSlot<DdRouter>,
    /// 飞书长连接 Router（惰性建连、常热复用；连接死亡后按需重连）。
    fs_router: conn_slot::ConnSlot<FsRouter>,
    /// Telegram 长轮询 Router（惰性建连、常热复用；单一 offset）。
    tg_router: conn_slot::ConnSlot<TgRouter>,
    /// Slack Socket Mode Router（惰性建连、常热复用；连接死亡后按需重连）。
    sl_router: conn_slot::ConnSlot<SlRouter>,
    /// 最近一次已知配置快照（config watch 据此比对差异，决定哪些 Router 需失效，A12）。
    config: Mutex<AppConfig>,
    /// Metadata stamp of `config.json` at the last load, for fast FSEvents-lag bypass on inbox mode.
    config_file_stamp: Mutex<Option<ConfigFileStamp>>,
    /// 版本自更新快照（后台检查 / 指纹监听维护，握手与广播据此告知弹窗）。
    update: Mutex<UpdateSnapshot>,
    /// Agent lifecycle registry (lifecycle tracking spec D3).
    agents: Arc<AgentRegistry>,
    agent_controls: crate::agents::control::ControlStore,
    /// Antigravity sub-agent conversations folded into the conversation that started them (spec
    /// D17). In memory only; found again from the transcripts after a restart.
    antigravity_trees: antigravity_tree::Trees,
    failure_confirmations: failure_confirmation::Cards,
    /// Agent 插话队列（spec agent-interject）：内存常驻，变更时落盘 `interject.json`。
    interject: crate::agents::interject::InterjectStore,
    /// Instance-local claims for explicit Feishu sends and withdrawals.
    #[cfg(target_os = "macos")]
    feishu_claims: std::path::PathBuf,
    /// In-flight queue acknowledgements, in append order for each CLI session.
    feishu_queued: Mutex<HashMap<String, PendingReceipts>>,
    #[cfg(test)]
    interject_receipt_trace: Mutex<Vec<(String, Vec<String>)>>,
    /// Away mode and per-session mute (`docs/specs/special-replies.md`): the daemon is the only
    /// writer of `state/away.json`.
    away: crate::daemon::away::AwayEngine,
    /// Short-lived Grok MCP session-binding candidates and process/instance partitions.
    side_bindings: crate::context_binding::SideChannelRegistry,
    /// 状态窗口订阅者的发送端列表（变化 / 心跳时推 `AgentsState`）。
    agent_subs: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<ServerMsg>>>,
    /// 菜单栏宿主订阅者的发送端列表（变化 / 心跳时推 `TrayState`）。
    /// **非保活**：该列表不参与空闲退出判定（见 `handle_tray_sub`），图标不得续命 daemon。
    tray_subs: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<ServerMsg>>>,
    /// 「IM 会话期自动激活」当前活跃槽（持久化、跨重启保留，仅由入站消息改变）。
    active_channel: Mutex<Option<String>>,
    /// 已启动入站监听器的注册表（防重复 spawn + 改配置时主动停旧监听并重建）。
    inbound_listeners: InboundRegistry,
    /// `/watch` 实时关注子系统（spec docs/specs/im-watch.md；飞书/Telegram/Slack）。
    watch: WatchState,
    /// 通用「单选卡」子系统（spec docs/specs/im-select-card.md；MVP 仅飞书）。
    select: SelectState,
    /// IM-created launches waiting to be associated with their lifecycle session.
    pending_launches: Mutex<Vec<PendingLaunchWatch>>,
    /// The marks the new-task form chose for tasks that are still starting, by launch id: put on
    /// the session when its Agent first reports under that id (docs/specs/session-marks.md §7).
    launch_marks: Mutex<session_edit::LaunchMarks>,
    /// 控制台焦点会话表（spec gui-agent-console C8）：每个 agents 订阅者至多一条；
    /// watch 引擎按签名推 `AgentDetail` 帧。随订阅连接断开清理，不持久化。
    gui_focus: Mutex<Vec<GuiFocusEntry>>,
    /// 上次广播时的「等待回答」会话集（排序去重）：变化才重推 AgentsState，
    /// 使 `waitingRequestId` 徽标在提问创建/完结时即时刷新（watch 引擎 tick 内比对）。
    last_waiting: Mutex<Vec<String>>,
    /// 每会话最近一条已完成问答（spec duplicate-ask-coalescing D5）：agent 被中断后原样重发
    /// 同一个提问时直接回放上次答案，不再打扰人。仅内存，daemon 换新即失效。
    replay: Mutex<crate::daemon::ask_dedup::ReplayCache>,
    /// iOS channel gateway (`docs/plans/ios-channel.md` §4.3), present while the channel is enabled
    /// and configured. See `ios.rs`.
    ios: conn_slot::ConnSlot<IosSlot>,
    /// Whether `todos.json` changed since the questions Agents left on todos were last looked at
    /// (`todo_questions`).
    todo_questions: todo_questions::Changes,
    /// Writes a session title into the Agent's own interface (`agents::native_title`); a test
    /// stands in for the Agents.
    native_titles: Arc<dyn crate::agents::native_title::Writer>,
}

/// 一条控制台焦点订阅（`tx` 即该 agents 订阅者的发送端；同一订阅者重设焦点就地更新）。
struct GuiFocusEntry {
    desktop: Option<(String, u64)>,
    tx: tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    session_id: String,
    /// 上一帧签名（内容不变不推）。
    last_sig: String,
    /// 上一帧是否工作中（引擎自适应 tick 用）。
    working: bool,
}

/// Unlike an IPC request, an inbound command has no open client connection to count.
/// Each detached reply takes its own guard before the listener can return.
#[must_use]
struct FeishuRequest(Arc<ServerState>);

impl Drop for FeishuRequest {
    fn drop(&mut self) {
        self.0.finish_activity();
    }
}

#[derive(Debug)]
struct IdleShutdown;

impl ServerState {
    // Other channels run as usual. A closed Feishu listener must never fall
    // through to the unguarded delivery path while cards are being finalized.
    fn begin_feishu_request(
        self: &Arc<Self>,
        channel_id: &str,
    ) -> Result<Option<FeishuRequest>, IdleShutdown> {
        if !cfg!(target_os = "macos") || channel_id != "feishu" {
            return Ok(None);
        }
        let idle = self.idle.lock().map_err(|_| IdleShutdown)?;
        if idle.exiting {
            return Err(IdleShutdown);
        }
        self.active.fetch_add(1, Ordering::SeqCst);
        Ok(Some(FeishuRequest(self.clone())))
    }

    fn finish_activity(&self) {
        if let Ok(mut idle) = self.idle.lock() {
            idle.last_active = Instant::now();
        }
        self.active.fetch_sub(1, Ordering::SeqCst);
    }

    /// 当前生效配置的快照。启动时 `load()` 初始化、config_watch 变更后刷新（`on_config_changed`），
    /// 密钥已解析。热路径（watch tick、入站消息、卡片回调、提交投放）一律读它，避免每次
    /// 「读盘 + JSON 解析 + macOS 钥匙串 IPC」；代价是配置变更后有 config_watch 去抖窗（~300ms）
    /// 的短暂陈旧，下一次读取即新。
    fn config_snapshot(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }
}

/// A server state for tests: draining (so nothing is spawned), no popup prewarm, everything empty.
#[cfg(test)]
fn test_state(directory: &std::path::Path) -> Arc<ServerState> {
    test_state_with_native(
        directory,
        Arc::new(crate::agents::native_title::Recording::default()),
    )
}

/// [`test_state`] whose Agents are the given native-title writer.
#[cfg(test)]
fn test_state_with_native(
    directory: &std::path::Path,
    native_titles: Arc<dyn crate::agents::native_title::Writer>,
) -> Arc<ServerState> {
    let mut config = AppConfig::default();
    config.general.popup_prewarm = false;
    config.session_title.enabled = Some(true);
    let collab_notify = Arc::new(tokio::sync::Notify::new());
    Arc::new(ServerState {
        activity_timeline: crate::agents::collab::timeline::ActivityTimelineStore::new(
            collab_notify.clone(),
        ),
        collab_notify,
        collab_supervision: Default::default(),
        pending_spawns: Mutex::default(),
        collab_rate_limiter: Mutex::default(),
        collab_audit: crate::agents::collab::audit::PeerAuditStore::for_test(directory),
        failure_confirmations: failure_confirmation::Cards::default(),
        startup_fp: lifecycle::Fingerprint { size: 0, hash: 0 },
        instance_id: String::new(),
        exe_path: String::new(),
        restart_hold: Default::default(),
        started_at: 0,
        active: AtomicUsize::new(1),
        idle: Mutex::new(IdleTimer::new()),
        shutdown: Default::default(),
        drain_generation: Default::default(),
        idle_exit: AtomicBool::new(false),
        drain_watch_started: AtomicBool::new(false),
        force_stop: AtomicBool::new(false),
        draining: AtomicBool::new(true),
        exit_intent: Mutex::new(Default::default()),
        closing: AtomicBool::new(false),
        remote: ios_multiplex::RemoteBridge::new(directory.to_owned()),
        registry: RequestRegistry::new(),
        recovery: None,
        popup_announcement: Default::default(),
        popup_focus: Mutex::new(PopupFocusArbiter::new()),
        popup_inbox: Mutex::new(Default::default()),
        inherited: inherited::Inherited::adopting([]),
        dd_router: Default::default(),
        fs_router: Default::default(),
        tg_router: Default::default(),
        sl_router: Default::default(),
        config: Mutex::new(config),
        config_file_stamp: Mutex::new(read_config_file_stamp()),
        update: Mutex::new(Default::default()),
        agents: Arc::new(AgentRegistry::new()),
        agent_controls: crate::agents::control::ControlStore::new(directory.join("controls")),
        antigravity_trees: Default::default(),
        interject: crate::agents::interject::InterjectStore::load_from(
            &directory.join("interject.json"),
        ),
        #[cfg(target_os = "macos")]
        feishu_claims: directory.join("feishu-cli-messages"),
        feishu_queued: Mutex::default(),
        interject_receipt_trace: Mutex::new(Vec::new()),
        away: crate::daemon::away::AwayEngine::in_memory(),
        side_bindings: Default::default(),
        agent_subs: Default::default(),
        tray_subs: Default::default(),
        active_channel: Mutex::new(None),
        inbound_listeners: Default::default(),
        watch: Default::default(),
        select: Default::default(),
        pending_launches: Default::default(),
        launch_marks: Default::default(),
        gui_focus: Default::default(),
        last_waiting: Default::default(),
        replay: Mutex::new(crate::daemon::ask_dedup::ReplayCache::new()),
        ios: Default::default(),
        todo_questions: Default::default(),
        native_titles,
    })
}

fn apply_popup_effects(state: &Arc<ServerState>, effects: Vec<PopupEffect>) {
    for effect in effects {
        let (request_id, message) = match effect {
            PopupEffect::PresentForeground { request_id } => {
                let message = ServerMsg::PresentPopup {
                    request_id: request_id.clone(),
                    presentation: PopupPresentation::Foreground,
                };
                (request_id, message)
            }
            PopupEffect::PresentBackground {
                request_id,
                cascade_index,
                behind_window_number,
            } => {
                let message = ServerMsg::PresentPopup {
                    request_id: request_id.clone(),
                    presentation: PopupPresentation::BackgroundCascade {
                        cascade_index,
                        behind_window_number,
                    },
                };
                (request_id, message)
            }
            PopupEffect::Focus { request_id } => {
                let message = ServerMsg::FocusPopup {
                    settings_tab: None,
                    request_id: request_id.clone(),
                };
                (request_id, message)
            }
        };
        let _ = state.registry.send_to_gui(&request_id, message);
    }
}

fn update_popup_focus(
    state: &Arc<ServerState>,
    update: impl FnOnce(&mut PopupFocusArbiter) -> Vec<PopupEffect>,
) {
    let effects = {
        let mut focus = state.popup_focus.lock().unwrap();
        update(&mut focus)
    };
    apply_popup_effects(state, effects);
}

#[derive(Clone)]
struct PendingLaunchWatch {
    id: String,
    channel: Option<String>,
    /// `(phone id, task.create message id)` when an iOS phone asked for the task: the matched
    /// session is reported to the phone's gateway instead of an IM channel.
    ios: Option<(String, String)>,
    kind: AgentKind,
    cwd: String,
    task_sha256: String,
    source_session_id: Option<String>,
    created_at: u64,
}

/// The folder of the task a launch id names, while the task is still waiting for its agent.
fn pending_launch_cwd(
    pending: &Mutex<Vec<PendingLaunchWatch>>,
    kind: AgentKind,
    launch_id: &str,
) -> Option<String> {
    pending
        .lock()
        .unwrap()
        .iter()
        .find(|item| item.kind == kind && item.id == launch_id)
        .map(|item| item.cwd.clone())
}

/// Whether an agent event is the start of the task `item` asked for. The launch id the helper puts
/// in the agent's environment is unique, so it pairs on its own wherever the agent reports no
/// directory (an `agy` outside a trusted workspace sends an empty one); a directory it does report
/// must still be the task's. The prompt hash is only a guess, so it needs the directory too.
fn pending_launch_matches(
    item: &PendingLaunchWatch,
    kind: AgentKind,
    cwd: Option<&str>,
    launch_id: Option<&str>,
    prompt_sha256: Option<&str>,
) -> bool {
    let same_cwd = |value: &str| crate::path_identity::equivalent(value, &item.cwd);
    item.kind == kind
        && if launch_id.is_some_and(|value| value == item.id) {
            cwd.is_none_or(same_cwd)
        } else {
            cwd.is_some_and(same_cwd)
                && prompt_sha256.is_some_and(|value| value == item.task_sha256)
        }
}

/// 「跟底」重发节流：同一订阅两次跟底之间的最短间隔（用户定案 30s）。
const WATCH_MOVE_THROTTLE_MS: u64 = 30_000;

/// MCP clears Agent environment markers, so IM delivery briefly waits for daemon's already-running
/// process-tree resolution. Popup remains non-blocking and receives its existing async update.
const IM_AGENT_RESOLVE_WAIT_MS: u64 = 200;

/// rewatchable entry 保留时限（秒）：超时后自动清理（路由失效、按钮不再可用）。
const REWATCHABLE_TTL_SECS: u64 = 600;

/// `/watch` 实时关注子系统的 daemon 侧状态。
#[derive(Default)]
struct WatchState {
    /// 活动订阅（agent 结束 / 空闲宽限期到期 / 用户取消即移除；每渠道上限 `watch::MAX_WATCHES`）。
    subs: Mutex<Vec<WatchEntry>>,
    /// 引擎唤醒信号（AgentEvent / 提问创建、完结 / 订阅变化）。
    notify: tokio::sync::Notify,
    /// 渠道 id → 卡片按钮回调路由任务句柄（随 Router 生命周期 / 订阅集合变化整体重建）。
    routes: Mutex<HashMap<String, WatchRouteHandle>>,
    /// 渠道 id → 「最后一条非 watch 消息」时刻（Unix 毫秒）——跟底判定的**淹没信号**。
    /// 只有非 watch 消息才算淹没：watch 卡之间互不影响（用户定案）。
    disturb: Mutex<HashMap<String, u64>>,
    /// 渠道 id → 缓存的传输客户端（连接池跨拍复用；Slack 免每拍 `open_dm`）。
    /// 配置变更时整体失效（见 `on_config_changed`）。
    clients: Mutex<HashMap<String, Arc<WatchClient>>>,
}

/// 一条活动的 watch 订阅（引擎工作台账；持久化时压成 `watch::PersistedWatch`）。
#[derive(Clone)]
struct WatchEntry {
    /// 卡片所在渠道 id（feishu / telegram / slack）。
    channel: String,
    /// 被关注 agent 的 session_id（身份键）。
    session_id: String,
    /// 实时状态卡的消息 id（编辑目标；跟底重发后换新）。渠道各异：飞书 open_message_id、
    /// Telegram message_id 十进制串、Slack 消息 ts、钉钉 outTrackId（自铸 uuid）。
    message_id: String,
    /// 展示编号（同 `/status`；daemon 生命周期内稳定，重启恢复时按 session 重解析）。
    seq: u64,
    created_at: u64,
    /// 上一帧签名：内容不变不编辑（防无谓编辑请求）。
    last_sig: String,
    /// 上次成功编辑时刻（Unix 毫秒）：每卡最短编辑间隔按渠道（`WatchClient::min_edit_interval_ms`）。
    last_edit_ms: u64,
    /// 连续编辑失败次数（≥5 自动退订：超时不可改 / 卡被删等）。
    fails: u32,
    /// 上一帧是否「工作中」（引擎自适应 tick：有工作中 2s，否则 10s；Idle 宽限期走后者）。
    working: bool,
    /// 当前卡发出时刻（Unix 毫秒）：与渠道 disturb 水位比较判定卡是否已被淹没。
    sent_at_ms: u64,
    /// 上次跟底重发时刻（Unix 毫秒）：30s 节流；提问答复完结时清零（下次更新立即跟底）。
    last_move_ms: u64,
    /// 终态已定格但保留路由供重新关注（仅 AutoStopped；引擎/上限/空闲退出跳过此类 entry）。
    rewatchable: bool,
}

/// watch 卡片回调路由任务的句柄：绑定特定 Router 实例与注册的卡片集合，
/// 任一变化（Router 重建 / 订阅增减）都停旧任务整体重建。
struct WatchRouteHandle {
    stop: Arc<tokio::sync::Notify>,
    router: WatchRouterRef,
    /// 任务注册路由时的卡片 message_id 集合（已排序，用于变更比较）。
    mids: Vec<String>,
}

/// 路由任务绑定的 Router 弱引用（按渠道类型分列，用于「同一存活 Router」比对）。
enum WatchRouterRef {
    Feishu(std::sync::Weak<FsRouter>),
    FeishuSelect(std::sync::Weak<FsRouter>, crate::feishu::router::CardRoutes),
    Telegram(std::sync::Weak<TgRouter>),
    Slack(std::sync::Weak<SlRouter>),
    DingTalk(std::sync::Weak<DdRouter>),
}

impl WatchRouterRef {
    /// 是否仍绑定同一个存活的 Router 实例。
    fn is_same_alive(&self, ch: &WatchChannelRouter) -> bool {
        match (self, ch) {
            (
                WatchRouterRef::Feishu(w) | WatchRouterRef::FeishuSelect(w, _),
                WatchChannelRouter::Feishu(r),
            ) => w
                .upgrade()
                .map(|x| Arc::ptr_eq(&x, r) && x.is_alive())
                .unwrap_or(false),
            (WatchRouterRef::Telegram(w), WatchChannelRouter::Telegram(r)) => w
                .upgrade()
                .map(|x| Arc::ptr_eq(&x, r) && x.is_alive())
                .unwrap_or(false),
            (WatchRouterRef::Slack(w), WatchChannelRouter::Slack(r)) => w
                .upgrade()
                .map(|x| Arc::ptr_eq(&x, r) && x.is_alive())
                .unwrap_or(false),
            (WatchRouterRef::DingTalk(w), WatchChannelRouter::DingTalk(r)) => w
                .upgrade()
                .map(|x| Arc::ptr_eq(&x, r) && x.is_alive())
                .unwrap_or(false),
            _ => false,
        }
    }
}

/// 某渠道当前的共享 Router（强引用，路由重建时用）。
enum WatchChannelRouter {
    Feishu(Arc<FsRouter>),
    Telegram(Arc<TgRouter>),
    Slack(Arc<SlRouter>),
    DingTalk(Arc<DdRouter>),
}

/// 通用「单选卡」子系统的 daemon 侧状态（spec docs/specs/im-select-card.md）。
/// 普通 picker 不持久化；`MsgCompose` 仅持久化不含正文的最小恢复记录，以便重启后定格旧输入卡。
/// 同台账挂 `/stage` Confirm 卡（spec im-diff-stage-transcript；不持久化，TTL 同 picker）。
struct SelectState {
    /// 活动的单选卡台账（被消费即移除；软上限 + TTL 兜底清理，见 `register_picker`）。
    pickers: Mutex<Vec<PickerEntry>>,
    /// `/stage` 确认卡台账（与 pickers 共享路由重建，message_id 并入 ensure_select_routes）。
    confirms: Mutex<Vec<ConfirmEntry>>,
    /// 渠道 id → 卡片按钮回调路由任务句柄（复用 watch 的 `WatchRouteHandle`）。
    routes: Mutex<HashMap<String, WatchRouteHandle>>,
    /// 异步请求重建 select/confirm 路由（打破 ensure_select_route_for ↔ card handler 的 async 环）。
    route_refresh: tokio::sync::Notify,
    /// 已消费 `/msg` 输入卡的短期 tombstone（key=`channel\nmessage_id`，value=过期秒）。
    /// 主要封住 Telegram 原始观察者与 ForceReply 路由并发消费时的重复入站窗口。
    msg_compose_tombstones: Mutex<HashMap<String, u64>>,
}

impl Default for SelectState {
    fn default() -> Self {
        let now = now_secs();
        let pickers: Vec<PickerEntry> = crate::msg_card::load_recovery()
            .into_iter()
            .filter_map(|item| {
                let payload =
                    crate::msg_card::encode_payload(&crate::msg_card::MsgComposePayload {
                        session_id: item.session_id,
                        expires_at: item.expires_at,
                        recovered: true,
                    })?;
                Some(PickerEntry {
                    channel: item.channel,
                    message_id: item.message_id,
                    kind: PickerKind::MsgCompose,
                    title: crate::i18n::tr(Lang::current(), "msgCard.recoveredTitle").to_string(),
                    options: Vec::new(),
                    payload: Some(payload),
                    created_at: now,
                    posted_ms: 0,
                })
            })
            .collect();
        Self {
            pickers: Mutex::new(pickers),
            confirms: Mutex::new(Vec::new()),
            routes: Mutex::new(HashMap::new()),
            route_refresh: tokio::sync::Notify::new(),
            msg_compose_tombstones: Mutex::new(HashMap::new()),
        }
    }
}

/// 单选卡种类（决定点选后做什么；接新命令只需加一档 + 其选中动作）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PickerKind {
    TaskWorkspace,
    TaskAgent,
    TaskPermission,
    TaskInputSource,
    ForkSource,
    ForkPermission,
    Watch,
    Status,
    Unwatch,
    /// 发送插话（`/msg` 无编号）：点选把 `PickerEntry::payload` 发给该 agent。
    Msg,
    /// `/msg` 一次性输入卡：`payload` 是 `MsgComposePayload`，选项恒空。
    MsgCompose,
    Diff,
    Stage,
    Transcript,
    /// `/todo` 的选项目卡：点选后发项目待办管理卡，或把 `payload` 文本加入项目。
    Todo,
    /// `/todo-rm` 的选项目卡：点选后本卡就地变身为该项目的逐条删除卡。
    TodoRm,
    /// 待办逐条删除卡：`options`＝待办条目 id，`payload`＝项目 key；点「删除」即移除并就地刷新。
    TodoRmEntry,
    /// 待办管理卡（飞书代码卡 / 钉钉提问卡模板）：无行按钮，仅表单「新增」提交；`payload`＝项目 key。
    TodoManage,
    /// `/yolo` 的会话选择卡（D53）：选项＝开着 YOLO 的 Codex session id，点「关闭」即关。
    Yolo,
}

/// `/stage` 确认卡台账（不持久化）。业务状态留在此处；通用 view 只负责展示与动作槽映射。
#[derive(Clone)]
struct ConfirmEntry {
    channel: String,
    message_id: String,
    git_root: std::path::PathBuf,
    paths_fp: String,
    /// 通用展示模型；wire slot 必须经它映射回 `/stage` 的稳定业务 action id。
    view: crate::confirm::ConfirmView,
    created_at: u64,
}

/// 一条活动的单选卡台账。选项快照仅存各选项的稳定 id（下标即按钮 idx），点击时按下标取 id。
#[derive(Clone)]
struct PickerEntry {
    channel: String,
    message_id: String,
    kind: PickerKind,
    /// 卡片当前标题快照（变身时随卡更新）：关停定格「已失效」终态卡时复用（第 15 轮定案）。
    title: String,
    /// Each button indexes a session ID, project key or todo entry ID. On macOS,
    /// Feishu status buttons use daemon-local sequence numbers to distinguish
    /// different agents sharing the same session ID.
    options: Vec<String>,
    /// `Msg` and `Todo` store the content to send. `MsgCompose` stores the target and expiry as JSON.
    /// `TodoRmEntry` stores the project key and `TodoManage` wraps that key in JSON.
    /// On macOS, Feishu `Status` pages share a response group ID. Otherwise `None`.
    payload: Option<String>,
    created_at: u64,
    /// 发卡时刻的渠道扰动水位（Unix 毫秒，同 `WatchState::disturb` 量纲）：与当前渠道水位比较判定
    /// 本单选卡是否仍位于会话底部（其后未再出现非 watch 消息）。用于「仅当单选卡还是最后一条
    /// 消息时才抑制 watch 跟底」（见 `select_is_last_on`）。
    posted_ms: u64,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskPickerPayload {
    #[serde(default)]
    target: Option<crate::codex_desktop::LaunchTarget>,
    #[serde(default)]
    workspace: String,
    #[serde(default)]
    kind: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForkPickerPayload {
    source_session_id: String,
    source_seq: u64,
    cwd: String,
    kind: AgentKind,
    #[serde(default)]
    title: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskInputSourcePayload {
    task: TaskPickerPayload,
    permission: crate::integrations::agent_launch::LaunchPermission,
    todos: Vec<crate::todos::TodoEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overflow_note: Option<String>,
}

const TASK_MANUAL_ACTION_ID: &str = "start";
const TASK_TODO_ACTION_PREFIX: &str = "todo:";

fn task_todo_label(todo: &crate::todos::TodoEntry, lang: Lang) -> String {
    let attachment_badge = if todo.attachments.is_empty() {
        String::new()
    } else {
        format!(
            " {}",
            crate::todos::attachment_badge(lang, todo.attachments.len())
        )
    };
    format!(
        "{}{}{}",
        crate::i18n::tr(lang, "whatsNext.todoPrefix"),
        todo.text,
        attachment_badge,
    )
}

/// 单选卡台账治理上限：每渠道最多留存的活动单选卡数（超出丢最旧）。
const SELECT_MAX_PICKERS_PER_CHANNEL: usize = 20;
/// 单选卡台账 TTL（秒）：超龄未消费即清理（兜底，避免长期累积）。
const SELECT_PICKER_TTL_SECS: u64 = 1800;

/// 入站监听注册表：渠道 id → 该监听任务的停止信号（`Notify`）。
///
/// 既防重复 spawn（已认领的渠道不再起第二个监听），又支持「改配置时主动停掉旧监听」：
/// `take` 出 stop 后 `notify` 即让旧任务退出、同时立刻释放认领，便于按新连接重建。
/// **释放按身份（`Arc::ptr_eq`）判定**：旧任务退出时只移除「自己那次」的认领，绝不误删
/// 配置变更后新建监听的认领（否则会出现两个监听并存）。
#[derive(Default)]
struct InboundRegistry {
    inner: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    /// A replacement listener can start while its predecessor is still handling a command.
    feishu_numbered: tokio::sync::Mutex<()>,
    /// Keep each status list together across listener replacements, independently of submissions.
    feishu_status_list: tokio::sync::Mutex<()>,
}

impl InboundRegistry {
    /// 认领某渠道的监听位：未被认领则插入新 stop 信号并返回；已被认领返回 None。
    fn claim(&self, id: &str) -> Option<Arc<tokio::sync::Notify>> {
        let mut map = self.inner.lock().unwrap();
        if map.contains_key(id) {
            return None;
        }
        let stop = Arc::new(tokio::sync::Notify::new());
        map.insert(id.to_string(), stop.clone());
        Some(stop)
    }

    /// 取出并移除某渠道的 stop 信号（改配置时用：拿到后 notify 停旧监听、同时释放认领）。
    fn take(&self, id: &str) -> Option<Arc<tokio::sync::Notify>> {
        self.inner.lock().unwrap().remove(id)
    }

    /// 身份安全释放：仅当当前登记的 stop 与 `token` 是同一实例（`Arc::ptr_eq`）时才移除。
    /// 监听任务退出时调——避免「改配置后旧任务迟到释放」误删新监听的认领。
    fn release(&self, id: &str, token: &Arc<tokio::sync::Notify>) {
        let mut map = self.inner.lock().unwrap();
        if map.get(id).map(|s| Arc::ptr_eq(s, token)).unwrap_or(false) {
            map.remove(id);
        }
    }
}

/// Daemon 维护的「自更新」当前态（广播给弹窗用）。
#[derive(Clone, Default)]
struct UpdateSnapshot {
    /// 远端有更新且未被忽略。
    available: bool,
    /// 最新正式版版本号。
    latest_version: String,
    /// 新二进制已落盘、待 drain 换新生效。
    pending: bool,
    pending_fp: Option<lifecycle::Fingerprint>,
}

/// 启动时从 `update.json` 还原快照：available 据本地版本重算；
/// pending 一律清零——刚启动的 daemon 运行的就是盘上二进制，不存在「更新的二进制在等生效」，
/// 若残留 pending（上次换新前由旧 daemon 落盘）会让弹窗错误地常驻「待生效」横条。
fn init_update_snapshot() -> UpdateSnapshot {
    let st = crate::update::state::load();
    if st.pending {
        crate::update::state::set_pending(false);
    }
    let mut snapshot = update_snapshot_from_state(&st);
    snapshot.pending = false;
    snapshot
}

fn update_snapshot_from_state(st: &crate::update::state::UpdateState) -> UpdateSnapshot {
    let available = !st.latest_version.is_empty()
        && crate::update::compare_versions(&st.latest_version, &crate::update::current_version())
            > 0
        && !st
            .dismissed_versions
            .iter()
            .any(|version| version == &st.latest_version);
    UpdateSnapshot {
        available,
        latest_version: st.latest_version.clone(),
        pending: st.pending,
        pending_fp: None,
    }
}

/// 由当前快照构造广播消息。
fn update_state_msg(state: &ServerState) -> ServerMsg {
    let u = state.update.lock().unwrap().clone();
    ServerMsg::UpdateState {
        available: u.available,
        latest_version: u.latest_version,
        pending: u.pending,
    }
}

/// 后台检查一次更新：查远端 → 落 `update.json` → 更新快照 → 有变化则广播。失败静默。
async fn check_for_update(state: &Arc<ServerState>) {
    match crate::update::check().await {
        Ok(info) => {
            let info = crate::update::persist_check_result(info, false);
            let dismissed = crate::update::state::is_dismissed(&info.latest_version);
            let available = info.available && !dismissed;
            let changed = {
                let mut u = state.update.lock().unwrap();
                let changed = u.available != available || u.latest_version != info.latest_version;
                u.available = available;
                u.latest_version = info.latest_version.clone();
                changed
            };
            if changed {
                broadcast_popup_state(state, update_state_msg(state));
                broadcast_tray_state(state);
            }
        }
        Err(e) => log(&format!("update check failed: {}", e)),
    }
}

/// Reload a successful manual check written by Settings or the GUI Host, then immediately update
/// all tray subscribers and open popup helpers.
fn refresh_update_snapshot(state: &Arc<ServerState>) {
    let next = update_snapshot_from_state(&crate::update::state::load());
    let changed = {
        let mut current = state.update.lock().unwrap();
        let changed = current.available != next.available
            || current.latest_version != next.latest_version
            || current.pending != next.pending;
        *current = UpdateSnapshot {
            pending_fp: current.pending_fp,
            ..next
        };
        changed
    };
    if changed {
        broadcast_popup_state(state, update_state_msg(state));
        broadcast_tray_state(state);
    }
}

fn broadcast_popup_state(state: &Arc<ServerState>, message: ServerMsg) {
    let shared = {
        let mut host = state.popup_inbox.lock().unwrap();
        let shared = host.sender();
        if let Some(sender) = &shared {
            if let ServerMsg::ConfigChanged { general } = &message {
                if let Some(next) = general
                    .get("newWindowDesign")
                    .and_then(serde_json::Value::as_bool)
                {
                    host.expect_mode_if_idle(next);
                }
            }
            // Serialize the expected mode and the config frame with the next assignment.
            if host.saved().is_some() || !matches!(message, ServerMsg::Recovery { .. }) {
                let _ = sender.send(message.clone());
            }
        }
        shared
    };
    state
        .registry
        .broadcast_to_guis_except(message, shared.as_ref());
}

/// 检测盘上二进制是否已被换新（应用内更新或外部 npm 更新）。变化则标记 pending + 广播。
fn check_pending_update(state: &Arc<ServerState>) {
    if state.closing.load(Ordering::SeqCst) {
        return;
    }
    // An unreadable binary is not a changed one: only two real measurements can differ.
    let now_fp = lifecycle::launch_fingerprint();
    if !now_fp.differs_from(&state.startup_fp) {
        return;
    }
    if !crate::development::routing::replacement_compatible() {
        return;
    }
    let changed = {
        let mut u = state.update.lock().unwrap();
        let was = u.pending && u.pending_fp == Some(now_fp);
        u.pending_fp = Some(now_fp);
        u.pending = true;
        !was
    };
    if changed {
        crate::update::state::set_pending(true);
        log("binary on disk changed; marking update pending");
        broadcast_popup_state(state, update_state_msg(state));
        broadcast_tray_state(state);
        // Long-lived clients may never send another Hello. Start the handoff once per target.
        let auto_restart = std::env::var("ASKHUMAN_DAEMON_AUTORESTART")
            .map(|v| v != "0")
            .unwrap_or(true)
            && *state.exit_intent.lock().unwrap() != super::handoff::Intent::Stop;
        if auto_restart {
            restart_guard::record(restart_guard::Yield {
                at_ms: now_ms(),
                trigger: restart_guard::Trigger::Disk,
                drained: !replacement_drain_ready(state),
                daemon_pid: std::process::id(),
                daemon_version: version(),
                from: state.startup_fp,
                to: now_fp,
                client: None,
            });
            log(&format!(
                "binary on disk changed; preparing live update (exe={} fp {} -> {})",
                state.exe_path,
                state.startup_fp.short(),
                now_fp.short(),
            ));
            request_exit(state, super::handoff::Intent::ReplaceOwnBinary);
            live_update::begin(state);
        }
    }
}

async fn serve(
    _lock: &LockGuard,
    exit: Arc<Mutex<super::handoff::Intent>>,
    startup_fp: lifecycle::Fingerprint,
    inherited: Arc<inherited::Inherited>,
    instance_id: &str,
    first_serve: bool,
) -> i32 {
    super::recovery::enter_daemon();
    let listener = match transport::bind() {
        Ok(l) => l,
        Err(e) => {
            log(&format!("failed to bind socket: {}", e));
            return 1;
        }
    };
    let exe_path = crate::executable::launch_path()
        .or_else(|_| std::env::current_exe())
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let started_at = now_secs();
    let meta = DaemonMeta {
        pid: std::process::id(),
        version: version(),
        protocol_version: ipc::PROTOCOL_VERSION,
        started_at,
        socket: transport::socket_path().display().to_string(),
        fingerprint: startup_fp,
    };
    if let Err(e) = lifecycle::write_meta(&meta) {
        log(&format!("failed to write daemon.json: {}", e));
    }
    // `exe` and `fp` name the binary this daemon came from, so a daemon that keeps being replaced by
    // another copy is traceable from the log alone.
    log(&format!(
        "started pid={} version={} protocol={} exe={} fp={}",
        meta.pid,
        meta.version,
        meta.protocol_version,
        exe_path,
        startup_fp.short(),
    ));
    if startup_fp.is_unknown() {
        // Every comparison against an unmeasured binary says "no evidence", so this process cannot
        // tell that the installed binary changed until it is restarted.
        log("could not measure the daemon binary at startup; update detection is off for this process");
    }
    #[cfg(target_os = "macos")]
    if super::spawn::is_macos_headless() {
        log("running headless outside the Aqua launchd job");
    }
    // A throwaway instance leaves its launchd job registered after its daemon exits. The daemons a person works with
    // release the jobs of instances that are gone for good, off the startup path.
    #[cfg(target_os = "macos")]
    if super::spawn::sweeps_orphaned_instance_jobs() {
        let _ = std::thread::Builder::new()
            .name("launchd-orphan-sweep".into())
            .spawn(|| {
                let released = super::spawn::release_orphaned_instance_jobs();
                if released > 0 {
                    log(&format!(
                        "released {released} launchd job(s) left by instances that no longer exist"
                    ));
                }
            });
    }

    // Ensure the user hooks directory exists and includes a sample script.
    crate::hooks::ensure_sample();

    // Stop and question-takeover compatibility migrations remain automatic. Lifecycle drift is
    // surfaced through the Agent integration update flow; it has no separate startup migration.
    //
    // Production daemon only. These rewrite the user-level Agent hook files so they point at THIS
    // executable and follow THIS home's preferences; an isolated / Dev Instance daemon would hijack
    // the production hooks (and, with a fresh home that has no preferences, drop `confirm`). Explicit
    // `AskHuman agents ...` commands are not affected. Any new startup migration of shared files
    // belongs inside this branch.
    if crate::dev_instance::is_dev_instance_context() {
        log("instance context: skipped the shared Agent hook migrations");
    } else {
        let migrated = crate::integrations::agent_stop::migrate_outdated();
        if !migrated.is_empty() {
            let names: Vec<&str> = migrated.iter().map(|kind| kind.as_str()).collect();
            log(&format!(
                "migrated outdated Stop confirmation hooks: {}",
                names.join(", ")
            ));
        }
        // 新增能力同理：已在 CLI/MCP mode 的 Claude 升级后即拿到提问接管 hook，无需手动开关一次。
        let migrated = crate::integrations::agent_ask_question::migrate_outdated();
        if !migrated.is_empty() {
            let names: Vec<&str> = migrated.iter().map(|kind| kind.as_str()).collect();
            log(&format!(
                "migrated outdated question takeover hooks: {}",
                names.join(", ")
            ));
        }
    }

    // Refresh the daemon's login item when the installed program or service template changes.
    sync_daemon_login_item();
    crate::integrations::agent_launch::cleanup_expired_records();

    // The DeepSeek Harness hosts connect to this process: it answers what other processes ask
    // about them, and the table they read starts empty (a daemon before this one cannot clear it).
    crate::dsh_host::serve_here();
    crate::dsh_host::manager().observe(crate::dsh_host::publish_hosts);
    crate::dsh_host::publish_hosts(crate::dsh_host::manager());

    let failure_confirmations =
        failure_confirmation::Cards::persistent(crate::paths::failure_cards_file());
    let agents = Arc::new(AgentRegistry::load(
        &failure_confirmations.retention_snapshot(),
    ));
    let registry = RequestRegistry::new();
    let recovery = loop {
        match live_update::Runtime::open(&registry) {
            Ok(runtime) => break runtime,
            Err(error)
                if error
                    .chain()
                    .any(|cause| cause.is::<super::recovery::IncompatibleSchemaError>()) =>
            {
                log(&format!(
                    "fatal: incompatible request recovery database: {error}"
                ));
                return 1;
            }
            Err(error) => {
                log(&format!("waiting to open request recovery: {error}"));
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    let interject = crate::agents::interject::InterjectStore::load_reconciled(
        &crate::paths::interject_file(),
        |id| completed_interjections(&recovery.store, id),
    );
    let collab_notify = Arc::new(tokio::sync::Notify::new());
    let state = Arc::new(ServerState {
        activity_timeline: crate::agents::collab::timeline::ActivityTimelineStore::new(
            collab_notify.clone(),
        ),
        collab_notify,
        collab_supervision: Default::default(),
        pending_spawns: Mutex::default(),
        collab_rate_limiter: Mutex::default(),
        collab_audit: Default::default(),
        startup_fp,
        instance_id: instance_id.to_owned(),
        exe_path,
        restart_hold: restart_guard::HoldState::default(),
        started_at,
        active: AtomicUsize::new(0),
        idle: Mutex::new(IdleTimer::new()),
        shutdown: tokio::sync::Notify::new(),
        drain_generation: Default::default(),
        idle_exit: AtomicBool::new(false),
        drain_watch_started: AtomicBool::new(false),
        force_stop: AtomicBool::new(false),
        draining: AtomicBool::new(false),
        exit_intent: Mutex::new(Default::default()),
        closing: AtomicBool::new(false),
        remote: Default::default(),
        registry,
        recovery: Some(recovery),
        popup_announcement: Default::default(),
        popup_focus: Mutex::new(PopupFocusArbiter::new()),
        popup_inbox: Mutex::new(super::popup_inbox::Host::default()),
        inherited,
        dd_router: Default::default(),
        fs_router: Default::default(),
        tg_router: Default::default(),
        sl_router: Default::default(),
        config: Mutex::new(crate::development::channel_safety::runtime_config(
            AppConfig::load(),
        )),
        config_file_stamp: Mutex::new(read_config_file_stamp()),
        update: Mutex::new(init_update_snapshot()),
        agents,
        agent_controls: crate::agents::control::ControlStore::load(),
        antigravity_trees: Default::default(),
        failure_confirmations,
        interject,
        #[cfg(target_os = "macos")]
        feishu_claims: crate::paths::state_dir().join("feishu-cli-messages"),
        feishu_queued: Mutex::default(),
        #[cfg(test)]
        interject_receipt_trace: Mutex::new(Vec::new()),
        away: crate::daemon::away::AwayEngine::load(),
        side_bindings: crate::context_binding::SideChannelRegistry::default(),
        agent_subs: Mutex::new(Vec::new()),
        tray_subs: Mutex::new(Vec::new()),
        active_channel: Mutex::new(crate::autochannel::load_active()),
        inbound_listeners: InboundRegistry::default(),
        watch: WatchState::default(),
        select: SelectState::default(),
        pending_launches: Mutex::new(Vec::new()),
        launch_marks: Default::default(),
        gui_focus: Mutex::new(Vec::new()),
        last_waiting: Mutex::new(Vec::new()),
        replay: Mutex::new(crate::daemon::ask_dedup::ReplayCache::new()),
        ios: Default::default(),
        todo_questions: Default::default(),
        native_titles: Arc::new(crate::agents::native_title::SystemWriter),
    });
    // Waiting for the inherited children starts before anything else can need the answer (the
    // restore below asks whether a kept popup host is still there).
    state.inherited.start();

    let mut background_tasks = Vec::new();
    #[cfg(target_os = "macos")]
    if super::spawn::is_macos_headless() {
        background_tasks.push(tokio::spawn(macos_gui::watch(state.clone())));
    }
    if let Some(recovery) = state.recovery.clone() {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            loop {
                if state.closing.load(Ordering::SeqCst) {
                    break;
                }
                if recovery.is_restoring() {
                    if let Err(error) = recovery.restore(&state).await {
                        log(&format!("waiting to restore pending requests: {error}"));
                    }
                } else if let Err(error) = recovery.maintain(&state) {
                    log(&format!("cannot maintain recovery callers: {error}"));
                }
                recovery.repair_surfaces(&state).await;
                if let Err(error) = cursor_reports::maintain(&state).await {
                    log(&format!("cannot retain Cursor away reports: {error}"));
                }
                if let Err(error) = notes::maintain(&state).await {
                    log(&format!("cannot present retained notes: {error}"));
                }
                if let Err(error) = todo_questions::maintain(&state).await {
                    log(&format!("cannot present todo questions: {error}"));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }));
    }
    #[cfg(target_os = "macos")]
    if crate::todo_sync::service::is_enabled() && crate::todo_sync::service::supported() {
        std::thread::spawn(crate::todo_sync::service::maintain_helper);
    }
    // SIGTERM = `daemon stop` (graceful). launchd `bootout`, user logout and a plain `kill <pid>`
    // all deliver SIGTERM; without a handler the process died on the spot, leaving no log line and
    // cutting every in-flight popup off. Each signal is handled exactly like `ClientMsg::Stop
    // { force: false }`: drain while requests are active, exit right away otherwise. (launchd still
    // SIGKILLs after the job's exit timeout, so a bootout-triggered drain is bounded to ~5s.)
    #[cfg(unix)]
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            use tokio::signal::unix::{signal, SignalKind};
            let Ok(mut term) = signal(SignalKind::terminate()) else {
                log("failed to install SIGTERM handler; termination will be abrupt");
                return;
            };
            while term.recv().await.is_some() {
                if request_stop(&state, false, "SIGTERM") {
                    state.shutdown.notify_one();
                }
            }
        }));
    }

    crate::cursor_desktop::start();

    background_tasks.push(tokio::spawn(agent_control::watch_codex_cli(state.clone())));
    background_tasks.push(tokio::spawn(agent_control::watch_cursor_log(state.clone())));

    // Failure cards the previous daemon had not seen answered come back once this one is serving.
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            failure_confirmation::restore(&state);
        }));
    }

    // The daemon owns desktop subscriptions and routes native prompts through the existing coordinator.
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            let bridge = crate::codex_desktop::shared();
            let mut requests = crate::codex_desktop::requests::Tracker::default();
            let mut was_enabled = false;
            loop {
                let config = crate::config::AppConfig::load_without_secrets();
                let enabled = crate::codex_desktop::integration_enabled();
                bridge.refresh(config.codex_desktop).await;
                let sessions = bridge.sessions.lock().unwrap().clone();
                for (id, session) in &sessions {
                    if session.meta.is_some() && session.connected {
                        agent_control::observe_desktop(&state, id, session);
                    }
                }
                requests.tick(&bridge, &state.registry.in_flight_agent_requests());
                if enabled || was_enabled {
                    broadcast_agents_state(&state);
                }
                was_enabled = enabled;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }));
    }

    // 空闲退出检查。
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            let timeout = idle_timeout();
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                // 保活模式（general.daemonLifecycle = keepalive）：永不因空闲退出（让 IM 随时可收）。
                // 每轮读一次配置（load_without_secrets：仅读 config.json，不碰钥匙串，开销可忽略）。
                let config = crate::config::AppConfig::load_without_secrets();
                if config.general.daemon_lifecycle == crate::config::DaemonLifecycleMode::KeepAlive
                    || crate::preferences_sync::active()
                    || crate::codex_desktop::available(&config.codex_desktop)
                    || crate::cursor_desktop::active(&config.cursor_desktop)
                    || crate::cursor_desktop::needs_cleanup()
                {
                    continue;
                }
                // A replacement may own the transition when this notification
                // arrives. Leave admission and the monitor active until commit.
                if idle_exit_due(&state, timeout) {
                    state.idle_exit.store(true, Ordering::SeqCst);
                    state.shutdown.notify_one();
                }
            }
        }));
    }

    // 配置实时生效（A12）：监听 config.json 变更 → 重载 + 失效改动的 Router + 通知活动 GUI。
    {
        let state = state.clone();
        background_tasks.push(crate::preferences_sync::spawn());
        let mut rx = config_watch::spawn();
        background_tasks.push(tokio::spawn(async move {
            while rx.recv().await.is_some() {
                on_config_changed(&state).await;
            }
        }));
    }

    // Questions Agents leave on todos: whoever changes todos.json (a CLI or MCP process, the todos
    // window, the iCloud sync), the maintenance loop looks at its questions again afterwards.
    {
        let state = state.clone();
        let mut rx = config_watch::spawn_file(crate::paths::state_dir(), "todos.json");
        background_tasks.push(tokio::spawn(async move {
            while rx.recv().await.is_some() {
                state.todo_questions.mark();
            }
        }));
    }

    // 渠道健康表变化（R7）→ 即时推一帧 TrayState（托盘警示实时出现/消失）。
    // 回调可能来自任意渠道 task；broadcast 内部自行 spawn，无订阅者时廉价早退。
    {
        let state = state.clone();
        crate::channels::health::set_notifier(move || {
            if !state.closing.load(Ordering::SeqCst) {
                broadcast_tray_state(&state);
            }
        });
    }

    // 临时目录清理（A10）：启动即清一次，之后每小时清理过期 temp/askhuman/<id>/。
    // 顺带轮转 daemon.log（超 5MB → 挪 .1 并清空；保活 daemon 长跑也不至无限增长）。
    background_tasks.push(tokio::spawn(async move {
        loop {
            cleanup_temp_dirs();
            crate::todos::cleanup_attachment_orphans();
            lifecycle::rotate_log_if_needed();
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    }));

    // 版本自更新：后台定期检查远端最新版（启动稍延迟一次，之后每 24h），有变化广播给弹窗。
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                check_for_update(&state).await;
                tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
            }
        }));
    }

    // 版本自更新：周期监听盘上二进制指纹（应用内更新 / 外部 npm 更新）→ 标记待生效并广播。
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                check_pending_update(&state);
            }
        }));
    }

    // Agent 生命周期：进程存活轮询 + TTL 兜底（spec D5/D12）。变化即持久化 + 推快照；
    // 有订阅窗口时每个 tick 都推（窗口的相对时间由前端自身 ticker 每秒刷新，这里只为状态变化兜底）。
    // 间隔取 15s：正常退出走事件驱动即时反映；只有 kill/崩溃这类漏事件才靠轮询兜底，
    // 15s 的判定延迟可接受，又能显著降低 daemon 空转唤醒。
    {
        let state = state.clone();
        background_tasks.push(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                // 在途 AskHuman 豁免：先给「正等待人类回答」的 agent 刷新活动，使其不被兜底降级。
                // pid 版覆盖有 pid 的 agent；session_id 版覆盖无 pid 的（Codex 共享 app-server /
                // Claude 被 scrub），两者并列（spec D25/D26 + Q1 甲）。
                state
                    .agents
                    .refresh_by_pids(&state.registry.in_flight_agent_pids());
                state
                    .agents
                    .refresh_by_session_ids(&state.registry.in_flight_agent_session_ids());
                // Todo claims (docs/specs/todo-collaboration.md I4): a conversation that waits for a
                // person's answer is alive however long that takes, so its leases keep running; one
                // that ended without a word (killed, crashed) never lets go of its claims itself.
                {
                    let waiting = state.registry.in_flight_agent_session_ids();
                    let ended = state.agents.ended_session_ids();
                    let _ = tokio::task::spawn_blocking(move || {
                        crate::todos::renew_claims_of_sessions(&waiting);
                        crate::todos::release_claims_of_ended_sessions(&ended);
                    })
                    .await;
                }
                // 进程存活轮询 + 无 pid TTL 兜底 + 「工作中」兜底超时（打断这类无 hook 场景）。
                let mut ended = Vec::new();
                let mut changed = state.agents.poll_liveness(&mut ended)
                    | state.agents.ttl_sweep(&mut ended)
                    | state.agents.working_backstop_sweep(working_backstop_secs());
                for (kind, id, was_working) in ended {
                    collab::session_ended(&state, kind, &id, was_working);
                }
                // Check sessions carrying explicit titles for later manual renames (last-writer-wins).
                let superseded = {
                    let agents = state.agents.clone();
                    let codex_config = state.config.lock().unwrap().codex_desktop.clone();
                    tokio::task::spawn_blocking(move || {
                        agents.reconcile_explicit_titles(&codex_config)
                    })
                    .await
                    .unwrap_or_default()
                };
                if !superseded.is_empty() {
                    changed = true;
                }
                if changed {
                    state.agents.persist();
                    state.collab_notify.notify_waiters();
                }
                state
                    .activity_timeline
                    .retain(&state.agents.listed_sessions());
                if !superseded.is_empty() {
                    state.watch.notify.notify_one();
                    for (kind, sid, new_title) in &superseded {
                        inbox::notify_session_title_changed(&state, *kind, sid, Some(new_title));
                        if let Some(gateway) = ios_gateway(&state) {
                            gateway.refresh_agents_now(ios_agents::agent_key(*kind, sid));
                        }
                    }
                }
                // 插话队列兜底清理（spec agent-interject D2/D8）：不再活动的会话（漏 session-end /
                // 进程死亡 / pid 轮换 / daemon 停机期间结束）清空其待送达条目、放行等待者。
                let ij_changed = state.agents.prune_interjections(&state.interject);
                if ij_changed {
                    state.interject.persist();
                }
                sweep(&state);
                antigravity_tree::sweep(&state);
                if changed || ij_changed || has_agent_subs(&state) {
                    broadcast_agents_state(&state);
                } else {
                    // Refresh uptime and IM connections even on ticks without an agent broadcast.
                    broadcast_tray_state(&state);
                }
            }
        }));
    }

    // 菜单栏图标已开启则兜底拉起 GUI 宿主（单实例去重；always 主要靠登录项）。
    maybe_spawn_gui_host(&state.config_snapshot());
    if has_display() {
        background_tasks.push(tokio::task::spawn_blocking(|| {
            let _ = crate::integrations::inbox_launcher::reconcile_from_config();
        }));
    }

    // 方案6：daemon ready 后预热一个弹窗实例（self-gated：关 / 无显示则不补）。新 daemon / 二进制换新
    // 后的首个弹窗仍冷，但其余请求都能命中热实例。
    maybe_topup_warm(&state);

    // 「存活即监听」：daemon 一就绪即在后台连启用的 IM 起入站监听（与工作中 agent / 在途提问 /
    // 自动激活开关无关），使在世期间任何 IM 消息都能被收到并回复。后台执行，不挡受理 / 弹窗关键路径；
    // 无启用 IM 时 `ensure_inbound_listeners` 自身零钥匙串直接返回。监听不计入保活，不阻止空闲退出。
    {
        let st = state.clone();
        background_tasks.push(tokio::spawn(async move {
            ensure_inbound_listeners(&st).await;
        }));
    }

    // iOS channel: connect to the broker as soon as the daemon is up (a no-op unless enabled).
    {
        let st = state.clone();
        background_tasks.push(tokio::spawn(async move {
            ensure_ios_gateway(&st).await;
        }));
    }

    // `/watch` 实时关注引擎（spec docs/specs/im-watch.md）：先恢复持久化订阅（重启后继续
    // 编辑同一张卡），再进入 Notify / 自适应 tick 循环。
    {
        let st = state.clone();
        background_tasks.push(tokio::spawn(async move {
            watch_restore_and_run(st).await;
        }));
    }

    // select/confirm 路由重建旁路任务：避免 card handler → ensure_select_routes 的 async 类型环。
    {
        let st = state.clone();
        background_tasks.push(tokio::spawn(async move {
            loop {
                st.select.route_refresh.notified().await;
                ensure_select_routes(&st).await;
            }
        }));
    }

    // `/msg` 输入卡恢复/过期引擎：启动即把上次异常退出留下的卡定格，之后每 15 秒收尾 TTL 到期卡。
    {
        let st = state.clone();
        background_tasks.push(tokio::spawn(async move {
            loop {
                finalize_expired_msg_compose_cards(&st).await;
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        }));
    }

    if first_serve {
        super::handoff::healthy(startup_fp);
    }
    let mut connections = Vec::<tokio::task::JoinHandle<()>>::new();
    loop {
        tokio::select! {
            _ = state.shutdown.notified() => {
                use super::handoff::Intent;
                // A notification may outlive the drain that sent it.
                let _transition = match &state.recovery {
                    Some(r) => Some(r.transition.lock().await),
                    None => None,
                };
                let current_intent = *state.exit_intent.lock().unwrap();
                let committed = state.recovery.as_ref().is_some_and(|r| r.committed.load(Ordering::SeqCst));
                let force = state.force_stop.load(Ordering::SeqCst);
                let idle_requested = state.idle_exit.swap(false, Ordering::SeqCst);
                match current_intent {
                    Intent::Exit if !force => {
                        if !idle_requested || !begin_idle_exit(&state, idle_timeout()) {
                            continue;
                        }
                        log("idle timeout reached; shutting down");
                        break;
                    }
                    Intent::Exit => {}
                    Intent::Stop => {
                        if let Some(runtime) = &state.recovery {
                            if !committed { runtime.abort_update(&state).await; }
                        }
                        if !force && state.registry.active_count() > 0 {
                            begin_drain(&state);
                            continue;
                        }
                    }
                    Intent::ReplaceOwnBinary if !committed && !state.draining.load(Ordering::SeqCst) => continue,
                    _ if !committed && !replacement_drain_ready(&state) => {
                        begin_drain(&state);
                        continue;
                    }
                    _ => {}
                }
                let intent = state.exit_intent.lock().unwrap();
                if *intent != current_intent { continue; }
                #[cfg(windows)]
                if current_intent == Intent::ReplaceOwnBinary && !committed {
                    if let Err(error) = super::handoff::prepare() {
                        log(&format!("update handoff preparation failed; keeping the old daemon: {error}"));
                        let mut intent = intent;
                        intent.clear_to_exit();
                        cancel_drain(&state);
                        continue;
                    }
                }
                state.closing.store(true, Ordering::SeqCst);
                break;
            },
            accepted = listener.accept() => match accepted {
                Ok((stream, _addr)) => {
                    let st = state.clone();
                    connections.retain(|task| !task.is_finished());
                    connections.push(tokio::spawn(async move { handle_conn(stream, st).await; }));
                }
                Err(e) => log(&format!("accept error: {}", e)),
            }
        }
    }

    for task in &background_tasks {
        task.abort();
    }
    for task in background_tasks {
        let _ = task.await;
    }
    *exit.lock().unwrap() = *state.exit_intent.lock().unwrap();

    // Shutting down: cancel any in-flight requests so their IM cards finalize to "Cancelled".
    // Unlike CLI-disconnect, the runtime is about to exit, so we give the finalize HTTP calls a
    // brief bounded window to land (sessions may take up to ~1s to notice the cancel + ~0.3s HTTP).
    // Failure cards are cancelled with everything else, but that is this process ending, not the
    // user dealing with them: freeze their record first so the successor brings them back.
    state.failure_confirmations.freeze();
    state.popup_focus.lock().unwrap().clear();
    let handing_off = state
        .recovery
        .as_ref()
        .is_some_and(|runtime| runtime.committed.load(Ordering::SeqCst))
        && *state.exit_intent.lock().unwrap() == super::handoff::Intent::ReplaceOwnBinary;
    if !handing_off {
        if let Some(runtime) = &state.recovery {
            if let Err(error) = runtime
                .store
                .set_metadata("multiplex_checkpoint", &Option::<()>::None)
            {
                log(&format!(
                    "cannot discard shutdown multiplex checkpoint: {error}"
                ));
            }
            if let Err(error) = runtime.cancel_pending() {
                log(&format!("cannot retain shutdown cancellations: {error}"));
            }
        }
        if state.registry.cancel_all_requests() > 0 {
            tokio::time::sleep(Duration::from_millis(2000)).await;
        }
    }

    // 第 15 轮定案：graceful 关停（drain/stop/install 换新）前把活动单选/确认卡定格「已失效」，
    // 避免重启后旧卡（台账不持久化）点击静默无响应。限时兜底，不拖关停。
    let _ = tokio::time::timeout(Duration::from_secs(8), finalize_all_select_cards(&state)).await;
    // The phones learn right away that this Mac is gone, instead of waiting for the broker's will.
    stop_ios_gateway(&state).await;

    // 方案6：关停前回收热实例（drop 连接 → 热进程收 EOF 自杀，不悬挂）。先置 `draining` 再回收，
    // 否则被回收的热实例走死亡分支会 `maybe_topup_warm` 又拉起一个新热进程（孤儿，daemon 已停）。
    // `begin_drain` 走的是同一道门（先 `draining=true` 再 `recycle_warm`）；plain stop/restart 此前漏了。
    state.draining.store(true, Ordering::SeqCst);
    recycle_warm(&state);

    // 退出前持久化 agent 注册表（spec D18：换新 / 闲退后由新 daemon 重载复核）。
    state.agents.persist();

    // 收尾：主动丢弃常热 Router（其 Drop 中止 reader 任务、关闭 IM 长连接），再清理 socket/meta。
    // 进行中的请求各自持有 Router Arc 克隆，故仅在无人持有时才真正断连。
    state.dd_router.invalidate();
    state.fs_router.invalidate();
    state.tg_router.invalidate();
    state.sl_router.invalidate();
    for connection in &connections {
        connection.abort();
    }
    for connection in connections {
        let _ = connection.await;
    }
    state.popup_inbox.lock().unwrap().detach();
    for entry in state.registry.in_flight_entries() {
        entry.gui.lock().unwrap().take();
    }
    for entry in state.registry.in_flight_confirm_entries() {
        entry.gui.lock().unwrap().take();
    }
    if let Some(runtime) = &state.recovery {
        runtime.release_workers();
    }
    cleanup();
    log("stopped");
    0
}

/// 管理面板操作的同步实现（blocking 线程内执行，spec codex-permission-remember §6.3）。
/// 摘要用 agent registry 增强标题 / 项目名；重置在 store 文件锁内原子完成，返回后
/// 下一次相关请求即重新弹窗（store 无内存缓存，每次匹配都重读文件）。
fn permission_rules_op(
    state: &Arc<ServerState>,
    op: ipc::PermissionRulesOp,
) -> ipc::PermissionRulesResult {
    use crate::permission_rules as store;
    match op {
        ipc::PermissionRulesOp::Summaries => {
            let sessions = store::session_summaries()
                .into_iter()
                .map(|summary| {
                    let (mut title, project_name) = state
                        .agents
                        .session_display(&summary.session_id)
                        .unwrap_or_default();
                    // The registry intentionally retains only active and recent-ended sessions,
                    // while permission grants can remain valid for 30 days. Resolve older Codex
                    // titles from their exact rollout on panel open so the list does not degrade
                    // into opaque session-id prefixes.
                    if title.is_empty() {
                        title = crate::agents::title::resolve_title(
                            crate::agents::AgentKind::Codex,
                            &summary.session_id,
                        )
                        .unwrap_or_default();
                    }
                    ipc::PermissionSessionGroup {
                        summary,
                        title,
                        project_name,
                    }
                })
                .collect();
            ipc::PermissionRulesResult::Summaries {
                sessions,
                global_count: store::global_rules().len(),
            }
        }
        ipc::PermissionRulesOp::SessionDetail { session_id } => ipc::PermissionRulesResult::Rules {
            rules: permission_rule_infos(store::session_rules(&session_id)),
        },
        ipc::PermissionRulesOp::GlobalDetail => ipc::PermissionRulesResult::Rules {
            rules: permission_rule_infos(store::global_rules()),
        },
        ipc::PermissionRulesOp::ResetSession { session_id } => ipc::PermissionRulesResult::Reset {
            removed: store::reset_session(&session_id),
        },
        ipc::PermissionRulesOp::ResetGlobal => ipc::PermissionRulesResult::Reset {
            removed: store::reset_global(),
        },
        ipc::PermissionRulesOp::DisableYolo { session_id } => ipc::PermissionRulesResult::Reset {
            removed: usize::from(store::disable_yolo(&session_id)),
        },
    }
}

fn permission_rule_infos(
    rules: Vec<crate::permission_rules::StoredRule>,
) -> Vec<ipc::PermissionRuleInfo> {
    use crate::permission_rules::{RuleKey, RULE_TTL_MS};
    rules
        .into_iter()
        .map(|rule| {
            let kind = match &rule.key {
                RuleKey::FileExact { .. } => "fileExact",
                RuleKey::FileProject { .. } => "fileProject",
                RuleKey::FileDisk => "fileDisk",
                RuleKey::McpTool { .. } => "mcpTool",
                RuleKey::NetworkHost { .. } => "networkHost",
                RuleKey::ShellExact { .. } => "shellExact",
                RuleKey::ShellPrefix { .. } => "shellPrefix",
                RuleKey::ShellRelaxed => "shellRelaxed",
                RuleKey::Yolo => "yolo",
            };
            let anchor = rule.last_used_at_ms.max(rule.created_at_ms);
            ipc::PermissionRuleInfo {
                kind: kind.to_string(),
                display: rule.key.display(),
                created_at_ms: rule.created_at_ms,
                last_used_at_ms: rule.last_used_at_ms,
                expires_at_ms: anchor.saturating_add(RULE_TTL_MS),
            }
        })
        .collect()
}

/// 控制阶段的产物：收到接管型消息（提交 / GUI 握手）或连接关闭。
enum Control {
    Recover {
        version: u32,
        operation: serde_json::Value,
    },
    Submit(Box<TaskRequest>),
    SubmitConfirm(Box<ConfirmTask>),
    Gui(String),
    PopupHost(String),
    PopupHostV7(String, Option<bool>),
    Desktop(Box<ipc::DesktopOp>),
    /// 方案6 预热弹窗握手：接管连接，入热池待命、等领用。
    GuiWarm,
    /// 状态窗口订阅：接管连接，持续推送 agent 快照。
    AgentsSub,
    /// 菜单栏宿主订阅：接管连接，持续推送 `TrayState`（非保活）。
    TraySub,
    /// A sidecar process of the Antigravity App checked in: the connection stays and carries
    /// its commands and results (not a keepalive).
    AntigravitySidecar(crate::antigravity_desktop::CheckIn),
    /// The resident child of a DeepSeek Harness host checked in: the connection stays and carries
    /// its commands and results (not a keepalive).
    DshHost(crate::dsh_host::CheckIn),
    PiHost(crate::pi_host::CheckIn),
    LegacyComposer,
    StopGateHold(tokio::sync::oneshot::Receiver<antigravity_tree::StopGateOutcome>),
    PassiveClosed,
    Closed,
}

// A saved decision is intent. Only IDs recorded with the terminal answer
// can settle a stale queue after a failed write or an interrupted recovery.
fn completed_interjections(
    store: &super::recovery::Store,
    id: &str,
) -> anyhow::Result<Vec<String>> {
    let Some(saved) = store.request(id)? else {
        return Ok(Vec::new());
    };
    if !matches!(saved.outcome, Some(super::recovery::Outcome::Ask(result)) if result.exit_code == 0)
    {
        return Ok(Vec::new());
    }
    match store.load_checkpoint(id, super::recovery::RENDERED_INTERJECTIONS)? {
        Some(ids) => Ok(serde_json::from_value(ids)?),
        None => Ok(Vec::new()),
    }
}

impl From<AgentKind> for QueueScope {
    fn from(kind: AgentKind) -> Self {
        if kind == AgentKind::Codex {
            Self::Codex
        } else {
            Self::Ordinary
        }
    }
}

impl QueueScope {
    fn for_name(kind: Option<&str>) -> Self {
        kind.and_then(AgentKind::parse)
            .map(Self::from)
            .unwrap_or_default()
    }

    // Desktop commands and composer callbacks include only a session ID. Expose numbered
    // input only if the registry identifies Codex unambiguously.
    fn for_session_id(state: &ServerState, sid: &str) -> Self {
        let mut scope = Self::Ordinary;
        for (kind, id) in state.agents.listed_sessions() {
            if id == sid {
                if kind != AgentKind::Codex {
                    return Self::Ordinary;
                }
                scope = Self::Codex;
            }
        }
        scope
    }
}

/// The interjection queue of one Agent session, as the answer to one of its requests sees it.
struct SessionInterjections {
    kind: Option<AgentKind>,
    state: std::sync::Weak<ServerState>,
    scope: QueueScope,
    session_id: String,
}

impl SessionInterjections {
    /// The switch controls new answers. Restored decisions still consult the
    /// queue for entries they can safely carry to a waiting caller.
    fn for_task(
        state: &Arc<ServerState>,
        task: &TaskRequest,
        saved_decision: Option<&serde_json::Value>,
    ) -> Option<Arc<dyn crate::app::coordinator::PendingInterjectionSource>> {
        let has_saved_input = saved_decision
            .and_then(|decision| decision["interjection_ids"].as_array())
            .is_some_and(|ids| !ids.is_empty());
        if !(has_saved_input || state.config_snapshot().experimental.agent_notes)
            || task.popup_kind() != crate::ipc::PopupRequestKind::Ask
            || task.native_request_id.is_some()
            || task.ask_user_question
        {
            return None;
        }
        let session_id = task
            .agent_session_id
            .as_ref()
            .filter(|id| !id.trim().is_empty())?;
        Some(Arc::new(Self {
            kind: task.agent_kind.as_deref().and_then(AgentKind::parse),
            state: Arc::downgrade(state),
            session_id: session_id.clone(),
            scope: QueueScope::for_name(task.agent_kind.as_deref()),
        }))
    }
}

impl crate::app::coordinator::PendingInterjectionSource for SessionInterjections {
    fn snapshot(
        &self,
        owner: std::sync::Weak<()>,
        saved_ids: Option<&[String]>,
    ) -> crate::agents::interject::AnswerSnapshot {
        self.state
            .upgrade()
            .map(|state| {
                state
                    .interject
                    .reserve_answer(&self.session_id, self.scope, owner, saved_ids)
            })
            .unwrap_or_default()
    }

    fn prepare(&self, owner: &std::sync::Weak<()>, ids: &[String], request_id: &str) -> bool {
        self.state.upgrade().is_some_and(|state| {
            state
                .interject
                .checkpoint_answer(&self.session_id, owner, ids, request_id)
        })
    }

    fn abandon(&self, owner: &std::sync::Weak<()>) {
        if let Some(state) = self.state.upgrade() {
            if state.interject.clear_handoff(&self.session_id, owner) {
                state.interject.persist();
            }
        }
    }

    fn remove_delivered(&self, ids: &[String]) {
        if let Some(state) = self.state.upgrade() {
            let (receipts, pending) = take_with_receipts(&state, &self.session_id, || {
                state
                    .interject
                    .remove_delivered(&self.session_id, self.scope, ids)
            });
            if let Some(receipts) = receipts {
                interjections_consumed(&state, &self.session_id, receipts, pending);
                record_consumption(
                    &state,
                    self.kind,
                    &self.session_id,
                    "askAnswer",
                    Some("AskHumanAnswer"),
                    &self.session_id,
                    ids,
                );
            }
        }
    }
}

/// What follows once queued messages have reached the Agent: persist the queue, refresh the agent
/// list, and tell the channels they were read.
fn interjections_consumed(
    state: &Arc<ServerState>,
    session_id: &str,
    receipts: crate::agents::interject::ReadReceipts,
    pending: PendingReceipts,
) {
    state.interject.persist();
    broadcast_agents_state(state);
    spawn_read_receipts(state, session_id, receipts, pending);
}

async fn answer_no_interjection(w: &mut Writer) {
    let _ = ipc::write_msg(
        w,
        &ServerMsg::InterjectDecision {
            control: None,
            action: crate::ipc::InterjectAction::None,
            text: String::new(),
            attachments: Vec::new(),
            interjections: Vec::new(),
        },
    )
    .await;
}

struct HookConsumeMeta {
    hook_event: Option<String>,
    thread_id: String,
}

impl HookConsumeMeta {
    fn from_poll(
        kind: AgentKind,
        observation: Option<&crate::agents::result::Observation>,
        session_id: &str,
        stop_drain: bool,
        tool: Option<&crate::ipc::ToolReport>,
    ) -> Self {
        let hook_event = observation
            .and_then(|o| o.hook_event_name.as_deref())
            .or_else(|| {
                if stop_drain {
                    return Some("Stop");
                }
                if kind == AgentKind::Antigravity {
                    return Some("PreInvocation");
                }
                tool.map(|tool| match tool.phase {
                    crate::ipc::ToolPhase::Pre => "PreToolUse",
                    crate::ipc::ToolPhase::Post => "PostToolUse",
                })
            });
        let thread_id = observation
            .and_then(|o| o.consumer_thread_id.as_deref())
            .unwrap_or(session_id);
        Self {
            hook_event: hook_event.map(str::to_owned),
            thread_id: thread_id.to_owned(),
        }
    }

    fn record(&self, state: &ServerState, kind: AgentKind, session_id: &str, op_ids: &[String]) {
        use crate::agents::messenger::{DeliveryAdapter, Transport};
        record_consumption(
            state,
            Some(kind),
            session_id,
            Transport::hook(kind).name(),
            self.hook_event.as_deref(),
            &self.thread_id,
            op_ids,
        );
    }
}

fn record_consumption(
    state: &ServerState,
    kind: Option<AgentKind>,
    session_id: &str,
    transport: &str,
    hook_event: Option<&str>,
    thread_id: &str,
    op_ids: &[String],
) {
    let consumed_at = now_ms();
    let hook = hook_event.unwrap_or("hook");
    let count = op_ids.len();
    let agent = kind.map(AgentKind::as_str).unwrap_or("unknown");
    log(&format!(
        "{transport} consumed: agent={agent} session={session_id} thread={thread_id} hook={hook} count={count} at={consumed_at} ops=[{}]",
        op_ids.join(",")
    ));
    if let Some(kind) = kind {
        let brief = format!("{hook} thread={thread_id} count={count}");
        state.activity_timeline.message_consumed(
            kind,
            session_id,
            hook.to_owned(),
            &brief,
            consumed_at,
            op_ids,
        );
    }
    if !op_ids.is_empty() {
        if let Err(error) = state.collab_audit.record_hook_consumed(
            op_ids,
            consumed_at,
            hook_event,
            Some(thread_id),
        ) {
            log(&format!("{transport} consumption audit failed: {error}"));
        }
    }
}

/// Capture the pending receipt order under the same lock as the dequeue.
async fn answer_interject_poll(
    state: &Arc<ServerState>,
    w: &mut Writer,
    kind: AgentKind,
    session_id: &str,
    stop_drain: bool,
    meta: &HookConsumeMeta,
) -> Option<Control> {
    use crate::prompts;
    let ((poll, split), pending) = take_with_receipts(state, session_id, || {
        if kind == AgentKind::Grok {
            let render = if stop_drain {
                prompts::stop_interjection_prompt
            } else {
                prompts::interject_lossless_context
            };
            state.interject.poll_budgeted(
                session_id,
                stop_drain,
                prompts::GROK_HOOK_CONTEXT_CHARS,
                |entries| render(entries).chars().count(),
            )
        } else if stop_drain {
            (state.interject.poll_for_stop(session_id), None)
        } else {
            (state.interject.poll(session_id), None)
        }
    });
    answer_interject_batch(state, w, kind, session_id, meta, (poll, pending), split).await
}

async fn answer_interject_batch(
    state: &Arc<ServerState>,
    w: &mut Writer,
    kind: AgentKind,
    session_id: &str,
    meta: &HookConsumeMeta,
    (poll, pending): (crate::agents::interject::PollOutcome, PendingReceipts),
    split: Option<crate::agents::interject::SplitCommit>,
) -> Option<Control> {
    use crate::agents::interject::PollOutcome;
    use crate::ipc::InterjectAction;
    let PollOutcome::Message {
        delivery,
        receipt_channels,
    } = poll
    else {
        answer_no_interjection(w).await;
        return None;
    };

    // Without a checkpoint a crash could replay the same numbered input.
    let prepared = state.interject.checkpoint_hook(session_id, &delivery);
    let delivered = prepared
        && ipc::write_msg(
            w,
            &ServerMsg::InterjectDecision {
                control: None,
                action: InterjectAction::Message,
                text: delivery.text.clone(),
                attachments: delivery.attachments.clone(),
                interjections: delivery.interjections(),
            },
        )
        .await
        .is_ok();
    if !delivered {
        if let Some(split) = split {
            state.interject.rollback_split(session_id, split);
        } else {
            collab::restore_failed_delivery(state, kind, session_id, delivery, receipt_channels);
        }
        state.interject.persist();
        broadcast_agents_state(state);
        if prepared {
            return Some(Control::Closed);
        }
        answer_no_interjection(w).await;
        return None;
    }

    let partial_split = split.as_ref().is_some_and(|s| s.has_remainder());
    let mut receipt_channels = receipt_channels;
    if let Some(split) = split {
        receipt_channels.extend(state.interject.commit_split(session_id, split));
    }
    let receipts = delivery.read_receipts(receipt_channels);
    let operations = (!partial_split).then(|| delivery.operation_ids());
    // Release the in-flight handoff before persisting the consumed queue.
    state.interject.commit_hook(session_id, delivery);
    interjections_consumed(state, session_id, receipts, pending);
    if let Some(ids) = operations {
        meta.record(state, kind, session_id, &ids);
    }
    None
}

async fn handle_conn(stream: Stream, state: Arc<ServerState>) {
    state.active.fetch_add(1, Ordering::SeqCst);
    let peer_pid = stream.peer_pid();
    let (r, w) = stream.into_split();
    let mut reader: Reader = Box::new(BufReader::new(r));
    let mut w: Writer = Box::new(w);

    let control = control_loop_from(&mut reader, &mut w, &state, peer_pid).await;
    let passive = matches!(control, Control::PassiveClosed);
    match control {
        Control::Recover { version, operation } => {
            live_update::handle(version, operation, reader, w, &state).await
        }
        Control::Submit(task) => handle_submit(*task, reader, w, &state).await,
        Control::SubmitConfirm(task) => handle_submit_confirm(*task, reader, w, &state).await,
        Control::Gui(token) => handle_gui(token, reader, w, &state).await,
        Control::Desktop(op) => ios_multiplex::desktop_connection(&state, *op, reader, w).await,
        Control::PopupHostV7(token, effective_persistent) => {
            inbox::handle_popup_host_v7(
                token,
                None,
                Default::default(),
                ipc::PROTOCOL_VERSION,
                false,
                effective_persistent,
                reader,
                w,
                &state,
            )
            .await
        }
        Control::PopupHost(token) => handle_popup_host(token, reader, w, &state).await,
        Control::GuiWarm => handle_gui_warm(reader, w, &state).await,
        Control::AgentsSub => handle_agents_sub(reader, w, &state).await,
        Control::TraySub => handle_tray_sub(reader, w, &state).await,
        Control::AntigravitySidecar(check_in) => {
            antigravity_link::handle_sidecar(reader, w, &state, check_in).await
        }
        Control::DshHost(check_in) => dsh_link::handle_host(reader, w, &state, check_in).await,
        Control::PiHost(check_in) => pi_link::handle_host(reader, w, &state, check_in).await,
        Control::LegacyComposer => handle_interject_composer(reader, w, &state).await,
        Control::StopGateHold(rx) => handle_stop_gate_hold(reader, w, &state, rx).await,
        Control::Closed | Control::PassiveClosed => {}
    }

    if passive {
        state.active.fetch_sub(1, Ordering::SeqCst);
    } else {
        state.finish_activity();
    }
}

/// 控制阶段：处理 Hello / Status / Stop（即时应答）；遇到 Submit / GuiHello 返回以便接管连接。
#[cfg(test)]
async fn control_loop(reader: &mut Reader, w: &mut Writer, state: &Arc<ServerState>) -> Control {
    control_loop_from(
        reader,
        w,
        state,
        Err(std::io::ErrorKind::Unsupported.into()),
    )
    .await
}

async fn control_loop_from(
    reader: &mut Reader,
    w: &mut Writer,
    state: &Arc<ServerState>,
    peer_pid: std::io::Result<u32>,
) -> Control {
    let mut negotiated_v7 = false;
    loop {
        let msg: Option<ClientMsg> = match ipc::read_msg(reader).await {
            Ok(m) => m,
            Err(e) => {
                log(&format!("read error: {}", e));
                return Control::Closed;
            }
        };
        let Some(msg) = msg else {
            return Control::Closed;
        }; // EOF / 对端关闭

        if state.closing.load(Ordering::SeqCst) {
            return Control::Closed;
        }
        match msg {
            ClientMsg::DesktopHello { protocol_version } => {
                negotiated_v7 = protocol_version == ipc::PROTOCOL_VERSION;
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::HelloAck(HelloAck {
                        protocol_version: ipc::PROTOCOL_VERSION,
                        daemon_version: version(),
                        status: HelloStatus::Ok,
                        reason: None,
                        agent_lifecycle_version: 1,
                    }),
                )
                .await;
            }
            ClientMsg::PopupHostHelloV7 {
                token,
                effective_persistent,
            } => return Control::PopupHostV7(token, effective_persistent),
            ClientMsg::DesktopV7(op) if negotiated_v7 => return Control::Desktop(op),
            ClientMsg::DesktopV7(_) => return Control::Closed,
            ClientMsg::Ios { ref op } if op.mac_management() && !negotiated_v7 => {
                return Control::Closed
            }
            ClientMsg::Recover { version, operation } => {
                return Control::Recover { version, operation }
            }
            ClientMsg::CodexDesktop { operation } => {
                let result = agent_control::desktop_operation(state, operation).await;
                let _ = ipc::write_msg(w, &ServerMsg::CodexDesktop { result }).await;
            }
            ClientMsg::CursorDesktop { operation } => {
                let result = crate::cursor_desktop::execute(operation).await;
                let _ = ipc::write_msg(w, &ServerMsg::CursorDesktop { result }).await;
            }
            ClientMsg::AntigravityDesktop { operation } => {
                // A task the New Task window creates is registered under its own conversation id
                // like one the phone or IM creates, so it can be watched before its first hook.
                let created_in = match &operation {
                    crate::antigravity_desktop::Operation::Create(request) if !request.dry_run => {
                        Some(request.cwd.clone())
                    }
                    _ => None,
                };
                let result = crate::antigravity_desktop::execute(operation).await;
                if let (Some(cwd), Ok(answer)) = (created_in, &result) {
                    if let Some(session_id) = answer["sessionId"].as_str() {
                        task_launch::register_app_session(state, session_id, &cwd);
                    }
                }
                let _ = ipc::write_msg(w, &ServerMsg::AntigravityDesktop { result }).await;
            }
            // A sidecar says who it is first. It sends no Hello: a sidecar can be an older build
            // than the daemon, and that must never make the daemon give way.
            ClientMsg::AntigravitySidecar {
                frame: crate::antigravity_desktop::Up::CheckIn(check_in),
            } => return Control::AntigravitySidecar(check_in),
            ClientMsg::AntigravitySidecar { .. } => {}
            ClientMsg::DshOperation { operation } => {
                // A task the New Task window creates is registered under its own session id like
                // one the phone or IM creates, so it can be watched before its first hook.
                let created_in = match &operation {
                    crate::dsh_host::Operation::Create(task) => Some(task.directory.clone()),
                    _ => None,
                };
                let result = crate::dsh_host::execute(operation).await;
                if let (Some(cwd), Ok(answer)) = (created_in, &result) {
                    if let Some(session_id) = answer["sessionId"].as_str() {
                        task_launch::register_dsh_session(
                            state,
                            session_id,
                            &cwd,
                            answer["hostPid"]
                                .as_u64()
                                .and_then(|pid| u32::try_from(pid).ok()),
                        );
                    }
                }
                let _ = ipc::write_msg(w, &ServerMsg::DshOperation { result }).await;
            }
            // A bridge says who its host is first, and sends no Hello either: a bridge can be an
            // older build than the daemon, and that must never make the daemon give way.
            ClientMsg::DshHost {
                frame: crate::dsh_host::Up::CheckIn(check_in),
            } => return Control::DshHost(check_in),
            ClientMsg::DshHost { .. } => {}
            ClientMsg::PiHost {
                frame: crate::pi_host::Up::CheckIn(check_in),
            } => return Control::PiHost(check_in),
            ClientMsg::PiHost { .. } => {}
            ClientMsg::AgentMessage { message } => {
                let result = agent_control::send_from_console(state, message).await;
                let _ = ipc::write_msg(w, &ServerMsg::AgentMessage { result }).await;
            }
            ClientMsg::SessionEdit { op } => match op {
                crate::agents::session_edit::Op::Collab { mut request } => {
                    if peer_pid.as_ref().ok() != Some(&request.caller.pid) {
                        if let Err(e) = &peer_pid {
                            log(&format!("Cannot identify collaboration peer: {e}"));
                        }
                        // The handler checks the master switch before refusing an unknown caller.
                        request.caller.pid = 0;
                    }
                    // Cancel any in-flight approval card immediately if the CLI/MCP caller drops
                    // or times out so a late click can never trigger an orphaned spawn/wake/adopt.
                    let result = tokio::select! {
                        result = collab::handle(state, request) => result,
                        _ = wait_cli_eof(reader) => {
                            return Control::Closed;
                        }
                    };
                    let _ = ipc::write_msg(w, &ServerMsg::SessionEdit { result }).await;
                }
                other => {
                    let result = session_edit::handle(state, other).await;
                    let _ = ipc::write_msg(w, &ServerMsg::SessionEdit { result }).await;
                }
            },
            ClientMsg::Hello(hello) => {
                // 已在排空：一律回 Draining（客户端等下线后用新二进制拉起重试）。
                if state.draining.load(Ordering::SeqCst) {
                    let ack = HelloAck {
                        agent_lifecycle_version: 1,
                        protocol_version: ipc::PROTOCOL_VERSION,
                        daemon_version: version(),
                        status: HelloStatus::Draining,
                        reason: Some("draining: waiting for active requests".to_string()),
                    };
                    let _ = ipc::write_msg(w, &ServerMsg::HelloAck(ack)).await;
                    continue;
                }
                let now_fp = lifecycle::launch_fingerprint();
                // 指纹按「内容哈希」比对（与路径/mtime 无关）：
                // 自身盘上二进制内容被换 / 客户端二进制内容不一致 / 协议不一致 → 过时，让位换新。
                // A side that could not be measured (unreadable file, fd exhaustion) is no evidence
                // of a change, so it never makes the daemon give way.
                let own_changed = now_fp.differs_from(&state.startup_fp);
                let protocol_differs = hello.protocol_version != ipc::PROTOCOL_VERSION;
                let mut stale = own_changed
                    || hello.fingerprint.differs_from(&state.startup_fp)
                    || protocol_differs;
                let auto_restart = std::env::var("ASKHUMAN_DAEMON_AUTORESTART")
                    .map(|v| v != "0")
                    .unwrap_or(true)
                    && *state.exit_intent.lock().unwrap() != super::handoff::Intent::Stop;
                let peer = restart_guard::Peer::from_hello(&hello);
                // Two differently built binaries in use at once make the daemon give way to each
                // other forever. Once the same pair has swapped twice within ten minutes, stop
                // giving way to a client that merely differs in content and serve it as it is
                // (spec daemon-graceful-drain §6). An upgrade (own binary changed on disk) and a
                // client on another protocol version are never held.
                if stale && auto_restart && restart_guard::holdable(own_changed, protocol_differs) {
                    match state.restart_hold.assess(
                        now_ms(),
                        state.startup_fp,
                        &peer,
                        restart_guard::load,
                    ) {
                        restart_guard::Verdict::Yield => {}
                        restart_guard::Verdict::Hold {
                            started,
                            log: log_due,
                            shared,
                        } => {
                            stale = false;
                            if started {
                                log(&format!(
                                    "restart hold: two binaries keep replacing each other's daemon; serving a {} \
                                     next to this daemon (v{} pid={} exe={} fp={}), automatic replacement paused",
                                    peer.describe(),
                                    version(),
                                    std::process::id(),
                                    state.exe_path,
                                    state.startup_fp.short(),
                                ));
                            } else if log_due {
                                log(&format!(
                                    "restart hold: still serving a {} ({} hellos shared)",
                                    peer.describe(),
                                    shared
                                ));
                            }
                        }
                    }
                }
                if stale && !crate::development::routing::replacement_compatible() {
                    stale = false;
                }
                // 过时且有在途请求 → 进入排空（不打断在途）；无在途 → 立即换新（零延迟）。
                let live_update = stale
                    && auto_restart
                    && own_changed
                    && !protocol_differs
                    && state.recovery.is_some();
                let draining =
                    stale && auto_restart && !live_update && !replacement_drain_ready(state);
                let restarting = stale && auto_restart && !live_update && !draining;
                let ack = HelloAck {
                    agent_lifecycle_version: 1,
                    protocol_version: ipc::PROTOCOL_VERSION,
                    daemon_version: version(),
                    status: if draining {
                        HelloStatus::Draining
                    } else if restarting {
                        HelloStatus::Restarting
                    } else {
                        HelloStatus::Ok
                    },
                    reason: if stale && auto_restart {
                        Some("binary or protocol changed".to_string())
                    } else {
                        None
                    },
                };
                negotiated_v7 = hello.protocol_version == ipc::PROTOCOL_VERSION
                    && ack.status == HelloStatus::Ok;
                let _ = ipc::write_msg(w, &ServerMsg::HelloAck(ack)).await;
                // Say who made the daemon give way: with several AskHuman copies installed the
                // client's version, path and pid are the only way to tell them apart afterwards.
                let yield_detail = if draining || restarting {
                    let trigger = restart_guard::trigger_for(own_changed, protocol_differs);
                    restart_guard::record(restart_guard::Yield {
                        at_ms: now_ms(),
                        trigger,
                        drained: draining,
                        daemon_pid: std::process::id(),
                        daemon_version: version(),
                        from: state.startup_fp,
                        to: if own_changed {
                            now_fp
                        } else {
                            hello.fingerprint
                        },
                        client: Some(peer.clone()),
                    });
                    format!(
                        "reason: {}; {}; daemon v{} pid={} exe={} fp={}",
                        trigger.label(),
                        peer.describe(),
                        version(),
                        std::process::id(),
                        state.exe_path,
                        state.startup_fp.short(),
                    )
                } else {
                    String::new()
                };
                if live_update {
                    request_exit(state, super::handoff::Intent::ReplaceOwnBinary);
                    live_update::begin(state);
                }
                if draining || restarting {
                    request_exit(
                        state,
                        if own_changed {
                            super::handoff::Intent::ReplaceOwnBinary
                        } else {
                            super::handoff::Intent::YieldToClient
                        },
                    );
                }
                if draining {
                    log(&format!(
                        "stale binary/protocol detected with active requests; draining ({yield_detail})"
                    ));
                    begin_drain(state);
                    continue;
                }
                if restarting {
                    state.draining.store(true, Ordering::SeqCst);
                    log(&format!(
                        "stale binary/protocol detected; shutting down for restart ({yield_detail})"
                    ));
                    state.shutdown.notify_one();
                    return Control::Closed;
                }
            }
            ClientMsg::Status => {
                refresh_inbox_config_if_disk_changed(state);
                let (popup_host_adopted, popup_host_reloadable) = {
                    let host = state.popup_inbox.lock().unwrap();
                    (host.adopted(), host.reloadable())
                };
                let info = StatusInfo {
                    system_fixture: crate::development::routing::fixture().ok().flatten(),
                    recovery_version: state
                        .recovery
                        .as_ref()
                        .map_or(0, |_| super::recovery::VERSION),
                    development_verification_version: crate::development::CAPABILITY_VERSION,
                    development_remote_outlets: with_ios(
                        available_im_channels(&state.config_snapshot()),
                        ios_can_deliver(state, &state.config_snapshot()),
                    )
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
                    pid: std::process::id(),
                    version: version(),
                    protocol_version: ipc::PROTOCOL_VERSION,
                    uptime_secs: now_secs().saturating_sub(state.started_at),
                    socket: transport::socket_path().display().to_string(),
                    active_requests: state.registry.active_count(),
                    im_connections: active_im_connections(state),
                    draining: state.draining.load(Ordering::SeqCst),
                    channel_issues: channel_issue_infos(),
                    instance_id: Some(state.instance_id.clone()),
                    exe_path: state.exe_path.clone(),
                    fingerprint: Some(state.startup_fp),
                    binary_conflict: state.restart_hold.snapshot(now_ms()).map(|hold| {
                        ipc::BinaryConflictInfo {
                            since_ms: hold.since_ms,
                            last_ms: hold.last_ms,
                            shared: hold.shared,
                            client_version: hold.peer.version,
                            client_protocol_version: hold.peer.protocol_version,
                            client_path: hold.peer.path,
                            client_pid: hold.peer.pid,
                        }
                    }),
                    popup_host_adopted,
                    popup_host_reloadable,
                };
                let _ = ipc::write_msg(w, &ServerMsg::Status(info)).await;
            }
            ClientMsg::Stop { force } => {
                let shutdown = request_stop(state, force, "stop");
                let _ = ipc::write_msg(w, &ServerMsg::Stopping).await;
                if shutdown {
                    state.shutdown.notify_one();
                }
                return Control::Closed;
            }
            ClientMsg::Submit(task) => return Control::Submit(Box::new(task)),
            ClientMsg::SubmitConfirm(task) => return Control::SubmitConfirm(task),
            ClientMsg::GuiHello { token } => return Control::Gui(token),
            ClientMsg::PopupHostHello { token } => return Control::PopupHost(token),
            // 方案6 预热弹窗握手（无 token）：接管连接入热池待命。
            ClientMsg::GuiWarmReady => return Control::GuiWarm,
            // Agent 生命周期事件上报（默认即发即走；`interject_poll=true` 时回一帧插话裁决）：
            // 更新注册表，变化则持久化 + 推订阅窗口。
            ClientMsg::AgentEvent {
                agent,
                event,
                session_id,
                pid,
                hint_pid,
                cwd,
                transcript_path,
                launch_id,
                prompt_sha256,
                ts,
                tool,
                interject_poll,
                stop_drain,
                failed,
                mut observation,
                stop_gate,
                title,
                clear_title,
                session_candidate,
                mcp_codex_result,
                silent,
                parent_session_id,
                sub_label,
            } => {
                let native_result = NativeTitleResult::from_event(&event);
                if event == "set-title" || native_result.is_some() {
                    let status = handle_set_session_title(
                        state,
                        &agent,
                        &session_id,
                        session_candidate.as_deref(),
                        hint_pid,
                        (!clear_title).then_some(title.as_deref().unwrap_or_default()),
                        native_result,
                        mcp_codex_result,
                    )
                    .await;
                    let _ = ipc::write_msg(
                        w,
                        &ServerMsg::Final {
                            stdout: status,
                            exit_code: 0,
                        },
                    )
                    .await;
                    return Control::PassiveClosed;
                }
                if let Some(signal) = observation
                    .as_ref()
                    .and_then(|observation| observation.control.as_deref())
                {
                    let allowed = agent == "pi"
                        && hint_pid == Some(signal.pid)
                        && crate::development::session::native_binding_allowed(
                            AgentKind::Pi,
                            &session_id,
                        );
                    let mut control = allowed
                        .then(|| state.agent_controls.poll(&session_id, signal).ok())
                        .flatten();
                    if let (Some(reply), Some(rename)) = (&mut control, &signal.rename) {
                        handle_pi_title_signal(state, &session_id, rename, reply).await;
                    }
                    let control = control.unwrap_or_default();
                    let _ = ipc::write_msg(
                        w,
                        &ServerMsg::InterjectDecision {
                            action: crate::ipc::InterjectAction::None,
                            text: String::new(),
                            attachments: vec![],
                            interjections: Vec::new(),
                            control: Some(Box::new(control)),
                        },
                    )
                    .await;
                    return Control::PassiveClosed;
                }
                if let (Some(kind), Some(ev)) =
                    (AgentKind::parse(&agent), LifecycleEvent::parse(&event))
                {
                    if !crate::development::session::native_binding_allowed(kind, &session_id) {
                        return Control::Closed;
                    }
                    // An Antigravity `Stop` asking whether it may raise its confirmation card. It
                    // applies nothing (the hook reports the end itself once the human decided), so
                    // it is answered, or held until the sub-agents are done, before anything else.
                    if stop_gate {
                        use crate::ipc::InterjectAction;
                        let answer = if kind == AgentKind::Antigravity {
                            antigravity_tree::gate(state, &session_id, ev, observation.as_deref())
                                .await
                        } else {
                            antigravity_tree::Gate::Card
                        };
                        let (action, hold) = match answer {
                            antigravity_tree::Gate::Card => (InterjectAction::None, None),
                            antigravity_tree::Gate::Skip => (InterjectAction::Skip, None),
                            antigravity_tree::Gate::Hold(rx) => (InterjectAction::Hold, Some(rx)),
                        };
                        let _ = ipc::write_msg(
                            w,
                            &ServerMsg::InterjectDecision {
                                control: None,
                                action,
                                text: String::new(),
                                attachments: Vec::new(),
                                interjections: Vec::new(),
                            },
                        )
                        .await;
                        match hold {
                            Some(rx) => return Control::StopGateHold(rx),
                            None => continue,
                        }
                    }
                    // The sub-agents of an Antigravity conversation are folded into it (spec D17).
                    let folded = if kind == AgentKind::Antigravity {
                        antigravity_tree::record(state, &session_id, ev, observation.as_deref())
                    } else {
                        None
                    };
                    let codex_subagent = kind == AgentKind::Codex
                        && crate::agents::result::is_codex_subagent_identity(
                            &session_id,
                            observation
                                .as_ref()
                                .and_then(|o| o.consumer_thread_id.as_deref()),
                            transcript_path.as_deref(),
                        );
                    let subagent = observation.as_ref().is_some_and(|o| o.subagent)
                        || folded.as_ref().is_some_and(|f| f.child)
                        || codex_subagent;
                    if interject_poll && subagent {
                        answer_no_interjection(w).await;
                    }
                    let poll = (interject_poll && !subagent).then(|| {
                        HookConsumeMeta::from_poll(
                            kind,
                            observation.as_deref(),
                            &session_id,
                            stop_drain,
                            tool.as_ref(),
                        )
                    });
                    // Apply Antigravity's PreInvocation first because it may start a turn.
                    let answer_after = kind == AgentKind::Antigravity;
                    // Only an eligible root poll may touch the queue. Take its batch
                    // under the turn guard and release it before socket I/O or PID lookup.
                    let guarded_poll = poll.as_ref().filter(|_| {
                        cfg!(target_os = "macos")
                            && kind == AgentKind::Codex
                            && ev == LifecycleEvent::Activity
                    });
                    let (poll_control, poll_display) = if let Some(meta) = guarded_poll {
                        // Older clients may report a completion only through the tool phase.
                        // Give the turn guard the same evidence as lifecycle bookkeeping.
                        if matches!(
                            tool.as_ref().map(|tool| tool.phase),
                            Some(ipc::ToolPhase::Post)
                        ) || matches!(
                            meta.hook_event.as_deref(),
                            Some("PostToolUse" | "PostToolUseFailure")
                        ) {
                            observation
                                .get_or_insert_with(Default::default)
                                .tool_finished = true;
                        }
                        #[cfg(target_os = "macos")]
                        let batch = state.agents.with_codex_poll_for(
                            &session_id,
                            observation.as_deref().unwrap_or(&Default::default()),
                            stop_drain,
                            |turn, display| {
                                let batch = take_with_receipts(state, &session_id, || {
                                    state.interject.poll_for_turn(&session_id, turn, stop_drain)
                                });
                                (batch, display)
                            },
                        );
                        #[cfg(not(target_os = "macos"))]
                        let batch = None;
                        let Some((batch, display)) = batch else {
                            answer_no_interjection(w).await;
                            continue;
                        };
                        (
                            answer_interject_batch(state, w, kind, &session_id, meta, batch, None)
                                .await,
                            Some(display),
                        )
                    } else {
                        if let Some(meta) = poll.as_ref().filter(|_| !answer_after) {
                            if let Some(control) =
                                answer_interject_poll(state, w, kind, &session_id, stop_drain, meta)
                                    .await
                            {
                                return control;
                            }
                        }
                        (None, None)
                    };

                    // What follows applies the event to the registry; an event the registry does
                    // not take leaves the block early (it used to leave the whole message).
                    'apply: {
                        // A matching UserPromptSubmit acknowledges the running turn. Applying it
                        // as a fresh TurnStart would replace that turn's identity and counters.
                        if ev == LifecycleEvent::TurnStart
                            && prompt_sha256.as_deref().is_some_and(|sha| {
                                state
                                    .agent_controls
                                    .confirm_steering_prompt(kind, &session_id, sha)
                            })
                        {
                            break 'apply;
                        }
                        // PID 解析：优先用显式 pid，否则从 hint_pid 走缓存/walk。
                        let resolved_pid =
                            pid.or_else(|| state.agents.resolve_pid(&session_id, kind, hint_pid));

                        let event_cwd = cwd.clone();
                        // An agent that reports no folder (an `agy` outside a trusted workspace
                        // sends an empty one) is still in the one its task was started in.
                        let cwd = crate::agents::session_info::workspace(kind, &session_id)
                            .or(cwd)
                            .or_else(|| {
                                launch_id.as_deref().and_then(|id| {
                                    pending_launch_cwd(&state.pending_launches, kind, id).or_else(
                                        || state.pending_spawns.lock().unwrap().cwd(id, kind),
                                    )
                                })
                            });
                        let mut observation = observation.or_else(|| {
                            use crate::agents::result::{Observation, TurnOutcome, TurnResult};
                            let mut legacy = Observation {
                                tool_started: matches!(
                                    tool.as_ref().map(|tool| &tool.phase),
                                    Some(crate::ipc::ToolPhase::Pre)
                                ),
                                tool_finished: matches!(
                                    tool.as_ref().map(|tool| &tool.phase),
                                    Some(crate::ipc::ToolPhase::Post)
                                ),
                                ..Observation::default()
                            };
                            if ev == LifecycleEvent::TurnEnd {
                                legacy.result = Some(TurnResult {
                                    notify: None,
                                    source: Some("legacyHook".into()),
                                    id: String::new(),
                                    outcome: if failed {
                                        TurnOutcome::Failed
                                    } else {
                                        TurnOutcome::Unknown
                                    },
                                    turn_id: None,
                                    reason: None,
                                    summary: None,
                                    at: 0,
                                });
                            }
                            Some(Box::new(legacy))
                        });
                        // A conversation that a message woke up announces its turn like any
                        // other; the message waiting for it is matched here, before the registry
                        // names the turn.
                        if let Some(observation) = observation.as_mut() {
                            observation.subagent = subagent;
                            agent_control::claim_turn_start(
                                state,
                                kind,
                                &session_id,
                                ev,
                                observation,
                            );
                        }
                        let ended_while_working = ev == LifecycleEvent::SessionEnd
                            && state.agents.session_working(kind, &session_id);
                        let applied = state.agents.apply_observed_after_poll(
                            kind,
                            ev,
                            &session_id,
                            resolved_pid,
                            cwd,
                            ts,
                            observation.as_deref(),
                            poll_display.as_ref(),
                        );
                        for (rotated_kind, rotated_sid, was_working) in applied.rotated {
                            collab::session_ended(state, rotated_kind, &rotated_sid, was_working);
                        }
                        // A newer turn can start during the write or metadata lookup.
                        // Keep the first decision, but never apply stale bookkeeping.
                        if !applied.accepted {
                            if applied.changed {
                                state.collab_notify.notify_waiters();
                                state.agents.persist();
                            }
                            break 'apply;
                        }
                        let mut changed = applied.changed;
                        if silent {
                            changed |= state.agents.set_silent(kind, &session_id, true);
                            if let Some(parent_id) = parent_session_id.as_deref() {
                                changed |= state.agents.attach_silent_parent(
                                    kind,
                                    &session_id,
                                    parent_id,
                                    sub_label.as_deref(),
                                );
                            }
                        } else if ev == LifecycleEvent::SessionStart {
                            changed |= state.agents.set_silent(kind, &session_id, false);
                        }
                        if ev == LifecycleEvent::TurnStart {
                            state.agent_controls.cancel_unsubmitted(kind, &session_id);
                        }
                        let started_control = (ev == LifecycleEvent::TurnStart)
                            .then(|| {
                                observation
                                    .as_ref()
                                    .and_then(|observation| {
                                        state.agent_controls.started(
                                            kind,
                                            &session_id,
                                            observation.control_operation_id.as_deref(),
                                            observation.turn_id.as_deref(),
                                        )
                                    })
                                    .and_then(|operation| operation.started_control())
                            })
                            .flatten();
                        if let Some(path) = transcript_path.as_deref().and_then(|path| {
                            crate::agents::session_paths::register(
                                kind,
                                &session_id,
                                path,
                                event_cwd.as_deref(),
                            )
                        }) {
                            changed |= state.agents.set_transcript_path(kind, &session_id, path);
                        }
                        if let Some(launch_id) = launch_id.as_deref() {
                            changed |= collab::observe_spawn(state, launch_id, kind, &session_id);
                            changed |= state.agents.set_launch_id(&session_id, launch_id);
                            session_edit::apply_launch_mark(state, kind, &session_id, launch_id);
                        }
                        let reported = collab::observe_lifecycle(
                            state,
                            kind,
                            &session_id,
                            ev,
                            failed || ended_while_working,
                        );
                        if changed {
                            state.agents.persist();
                            broadcast_agents_state(state);
                            state.collab_notify.notify_waiters();
                        }
                        if matches!(ev, LifecycleEvent::SessionStart | LifecycleEvent::TurnStart) {
                            if let Some(ref path) = event_cwd {
                                let _ = crate::agents::workspaces::add(
                                    std::path::Path::new(path),
                                    false,
                                );
                            }
                        }
                        // The todos a conversation claimed are free again once its turn or itself is over
                        // (a Stop that the human continues is not reported as a turn end).
                        if matches!(ev, LifecycleEvent::TurnEnd | LifecycleEvent::SessionEnd) {
                            release_todo_claims(kind, &session_id);
                        }
                        if matches!(ev, LifecycleEvent::SessionEnd) {
                            state.agents.clear_pid_cache(&session_id);
                            if state.interject.end_session_for(&session_id, kind.into()) {
                                state.interject.persist();
                            }
                            session_ended(state, &session_id);
                        }
                        let tool_failed = failed
                            || observation
                                .as_ref()
                                .and_then(|o| o.result.as_ref())
                                .is_some_and(|r| r.outcome.needs_attention());
                        state.activity_timeline.record(
                            kind,
                            &session_id,
                            ev,
                            tool.as_ref(),
                            tool_failed,
                            now_ms(),
                        );
                        match tool {
                            Some(crate::ipc::ToolReport {
                                phase: crate::ipc::ToolPhase::Pre,
                                name,
                                object,
                            }) => state.agents.set_current_tool_after_poll(
                                kind,
                                &session_id,
                                resolved_pid,
                                name,
                                object,
                                poll_display.as_ref(),
                            ),
                            Some(crate::ipc::ToolReport {
                                phase: crate::ipc::ToolPhase::Post,
                                ..
                            }) => state.agents.clear_current_tool_after_poll(
                                kind,
                                &session_id,
                                poll_display.as_ref(),
                            ),
                            None => {}
                        }
                        ensure_inbound_listeners(state).await;
                        state.watch.notify.notify_one();
                        if !reported {
                            failure_confirmation::observe(state, kind, &session_id, ev);
                        }
                        if let Some(gateway) = ios_gateway(state) {
                            gateway.agent_event(crate::ios::gateway::AgentEventInfo {
                                agent_key: ios_agents::agent_key(kind, &session_id),
                                event: ios_agents::event_kind(ev),
                                failed,
                                result: state.agents.last_turn_result(kind, &session_id),
                                started_control,
                            });
                        }
                        if matches!(ev, LifecycleEvent::TurnStart) {
                            match_pending_launch_watch(
                                state,
                                kind,
                                &session_id,
                                event_cwd.as_deref(),
                                launch_id.as_deref(),
                                prompt_sha256.as_deref(),
                            )
                            .await;
                        }
                    }
                    // A failed write closes the connection even when a newer turn
                    // superseded the poll during metadata lookup.
                    if let Some(control) = poll_control {
                        return control;
                    }
                    if let Some(meta) = poll.as_ref().filter(|_| answer_after) {
                        if let Some(control) =
                            answer_interject_poll(state, w, kind, &session_id, stop_drain, meta)
                                .await
                        {
                            return control;
                        }
                    }
                    if let Some(folded) = folded {
                        antigravity_tree::follow_up(state, &session_id, folded).await;
                        state.collab_notify.notify_waiters();
                    }
                } else if interject_poll {
                    answer_no_interjection(w).await;
                }
            }
            ClientMsg::McpInstanceRegister {
                mcp_instance_id,
                project,
                server_pid,
                parent_pid_hint,
            } => {
                state
                    .side_bindings
                    .register(mcp_instance_id, project, server_pid, parent_pid_hint);
            }
            ClientMsg::GrokBindingPending {
                agent_session_id,
                qualified_tool_name,
                arguments_sha256,
                project,
                hook_parent_hint,
                tool_use_id,
                created_at_ms,
            } => {
                state.side_bindings.add_pending(
                    agent_session_id,
                    qualified_tool_name,
                    arguments_sha256,
                    project,
                    hook_parent_hint,
                    tool_use_id,
                    created_at_ms,
                );
            }
            ClientMsg::GrokBindingClaim {
                mcp_instance_id,
                project,
                tool_name,
                arguments_sha256,
                server_pid,
            } => {
                let claimed = state.side_bindings.claim(
                    &mcp_instance_id,
                    &project,
                    &tool_name,
                    &arguments_sha256,
                    server_pid,
                );
                let reply = ServerMsg::GrokBindingClaim {
                    agent_kind: claimed
                        .as_ref()
                        .map(|binding| binding.agent_kind.as_str().to_string()),
                    agent_session_id: claimed.map(|binding| binding.session_id),
                };
                let _ = ipc::write_msg(w, &reply).await;
            }
            // 状态窗口订阅：接管连接持续推送。
            ClientMsg::AgentsSubscribe => return Control::AgentsSub,
            // 焦点会话消息只在 agents 订阅连接上有意义（handle_agents_sub 处理）；此处忽略。
            ClientMsg::AgentsFocus { .. } => {}
            // 菜单栏宿主订阅：接管连接持续推送 TrayState（非保活）。
            ClientMsg::TraySubscribe => return Control::TraySub,
            ClientMsg::RefreshUpdateState => refresh_update_snapshot(state),
            // GUI 启动新任务后切活跃槽到 popup（spec gui-agent-task-launch G11）：走统一
            // set_active_channel（自然获得旧 IM 反激活回执与 auto-end-watch 语义），无回包。
            ClientMsg::ActivatePopupSlot => {
                let _ = set_active_channel(state, "popup").await;
            }
            ClientMsg::RegisterLaunch {
                id,
                kind,
                cwd,
                task_sha256,
                source_session_id,
            } => {
                let cleanup_id = id.clone();
                state
                    .pending_launches
                    .lock()
                    .unwrap()
                    .push(PendingLaunchWatch {
                        id,
                        channel: None,
                        ios: None,
                        kind,
                        cwd,
                        task_sha256,
                        source_session_id,
                        created_at: now_secs(),
                    });
                let cleanup_state = state.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    cleanup_state
                        .pending_launches
                        .lock()
                        .unwrap()
                        .retain(|item| item.id != cleanup_id);
                });
            }
            ClientMsg::CancelLaunch { id } => {
                state
                    .pending_launches
                    .lock()
                    .unwrap()
                    .retain(|item| item.id != id);
            }
            // 托盘「待答」子菜单点击：聚焦/闪烁对应请求的弹窗（即发即走，无回包）。
            ClientMsg::FocusRequest {
                request_id,
                settings_tab,
            } => {
                if request_id.is_empty() {
                    let acknowledge = settings_tab.is_some();
                    let opened = open_inbox(state, settings_tab).await;
                    if acknowledge {
                        let reply = if opened {
                            ServerMsg::Accepted { request_id }
                        } else {
                            ServerMsg::Error {
                                message: "Workspace settings unavailable".into(),
                            }
                        };
                        let _ = ipc::write_msg(w, &reply).await;
                    }
                } else if !focus_inbox_request(state, &request_id) {
                    update_popup_focus(state, |focus| focus.claim_and_focus(&request_id));
                }
            }
            // 状态窗口手动把某 agent 置空闲（纠正漏 hook 卡「工作中」）：变化则持久化 + 推订阅窗口。
            ClientMsg::AgentForceIdle { session_id } => {
                if state.agents.force_idle(&session_id) {
                    state.agents.persist();
                    broadcast_agents_state(state);
                }
            }
            ClientMsg::InterjectComposer { .. } => return Control::LegacyComposer,
            ClientMsg::InterjectSubmit {
                session_id,
                text,
                attachments,
                operation_id,
                expected_revision,
            } => {
                let result = submit_interjection(
                    state,
                    &session_id,
                    &text,
                    attachments,
                    crate::agents::messenger::QueueMode::ReplaceOrdinary,
                    operation_id,
                    expected_revision,
                )
                .await;
                let _ = ipc::write_msg(w, &ServerMsg::AgentMessage { result }).await;
            }
            ClientMsg::InterjectAppend {
                session_id,
                text,
                attachments,
                operation_id,
            } => {
                note_requested_ask(state, &session_id, &text);
                let result = submit_interjection(
                    state,
                    &session_id,
                    &text,
                    attachments,
                    crate::agents::messenger::QueueMode::Append,
                    operation_id,
                    None,
                )
                .await;
                let _ = ipc::write_msg(w, &ServerMsg::AgentMessage { result }).await;
            }
            // 撤回待送达。
            ClientMsg::InterjectClear { session_id } => {
                let scope = QueueScope::for_session_id(state, &session_id);
                let _ = clear_interjections(state, &session_id, scope);
            }
            // 查询待送达全文（composer 预填 / IM 回显）。
            ClientMsg::InterjectQuery {
                session_id,
                editable,
            } => {
                let _ = ipc::write_msg(w, &interject_state(state, &session_id, editable)).await;
            }
            // 权限授权管理面板（spec codex-permission-remember §6.3）：daemon 是 rule store 的
            // 唯一写入方；store 操作走文件锁（阻塞），放 blocking 线程执行，完成后回一帧。
            ClientMsg::PermissionRules { op } => {
                let result = {
                    let state = state.clone();
                    tokio::task::spawn_blocking(move || permission_rules_op(&state, op)).await
                };
                match result {
                    Ok(result) => {
                        let _ = ipc::write_msg(w, &ServerMsg::PermissionRules { result }).await;
                    }
                    Err(_) => {
                        let _ = ipc::write_msg(
                            w,
                            &ServerMsg::Error {
                                message: "permission rules task failed".to_string(),
                            },
                        )
                        .await;
                    }
                }
            }
            // Away mode and mute: read or change the state, reply with the picture afterwards.
            ClientMsg::Away { op } => {
                let snapshot = apply_away_op(state, &op);
                let _ = ipc::write_msg(w, &ServerMsg::Away { snapshot }).await;
            }
            // iOS channel management (settings window / CLI): the gateway lives in this daemon.
            ClientMsg::Ios { op } => {
                let reply = match handle_ios_op(state, op).await {
                    Ok(result) => ServerMsg::Ios { result },
                    Err(message) => ServerMsg::Error { message },
                };
                let _ = ipc::write_msg(w, &reply).await;
            }
            // 自动识别（Q6）：就地处理（可能阻塞至多 120s 等用户发码），完成后回结果继续循环。
            // 排空期拒绝（兜底；正常情况下客户端在 Hello 即被挡住而回退进程内识别）。
            ClientMsg::Detect(req) => {
                if state.draining.load(Ordering::SeqCst) {
                    let _ = ipc::write_msg(
                        w,
                        &ServerMsg::Error {
                            message: "daemon is draining".to_string(),
                        },
                    )
                    .await;
                } else {
                    handle_detect(&req, state, reader, w).await
                }
            }
            // Answer 只应在 GUI 接管阶段出现；控制阶段收到即忽略。
            ClientMsg::Answer { .. }
            | ClientMsg::ConfirmAnswer { .. }
            | ClientMsg::ConfirmReady { .. }
            | ClientMsg::PopupReady { .. }
            | ClientMsg::PopupFocused { .. }
            | ClientMsg::PopupRows { .. }
            | ClientMsg::PopupDismissed { .. } => {}
            ClientMsg::PopupHostIdle { .. } => {}
        }
    }
}

/// 进入排空状态（幂等）：首次置位时 spawn 看门狗，在途请求全部完结后触发退出。
fn replacement_drain_ready(state: &ServerState) -> bool {
    state.registry.active_count() == 0
        && !state.remote.busy(&state.registry)
        && ios_gateway(state).map_or_else(
            || {
                crate::ios::multiplex::store::load(&state.remote.store_dir)
                    .is_ok_and(|m| m.peer_outbox.is_empty())
            },
            |g| !g.has_pending_outbound(),
        )
}

fn request_exit(state: &ServerState, next: super::handoff::Intent) {
    let mut intent = state.exit_intent.lock().unwrap();
    if state.closing.load(Ordering::SeqCst) {
        return;
    }
    intent.request(next);
    if *intent == super::handoff::Intent::Stop {
        ios_multiplex::RemoteBridge::detach_for_stop(state);
    }
}

fn request_stop(state: &Arc<ServerState>, force: bool, source: &str) -> bool {
    let mut intent = state.exit_intent.lock().unwrap();
    if state.closing.load(Ordering::SeqCst)
        || state
            .recovery
            .as_ref()
            .is_some_and(|r| r.committed.load(Ordering::SeqCst))
    {
        return false;
    }
    intent.request(super::handoff::Intent::Stop);
    ios_multiplex::RemoteBridge::detach_for_stop(state);
    state.draining.store(true, Ordering::SeqCst);
    if force {
        state.force_stop.store(true, Ordering::SeqCst);
        state.closing.store(true, Ordering::SeqCst);
        log(&format!("{source} requested (force)"));
    } else if state.registry.active_count() > 0 {
        log(&format!("{source} received with active requests; draining"));
        begin_drain(state);
        return false;
    } else {
        log(&format!("{source} requested; shutting down"));
    }
    true
}

pub(super) fn cancel_drain(state: &Arc<ServerState>) {
    state.drain_generation.fetch_add(1, Ordering::SeqCst);
    state.drain_watch_started.store(false, Ordering::SeqCst);
    state.draining.store(false, Ordering::SeqCst);
    broadcast_tray_state(state);
}

fn begin_drain(state: &Arc<ServerState>) {
    state.draining.store(true, Ordering::SeqCst);
    if state.drain_watch_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let my_gen = state.drain_generation.fetch_add(1, Ordering::SeqCst) + 1;
    // 方案6：进入排空即回收热实例（它是旧二进制；新 daemon 起来后再补热）。`draining` 已置位，
    // 故后续不会再补热；排空期到来的请求走冷路径（现有 drain 语义）。
    recycle_warm(state);
    broadcast_tray_state(state);
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            if !state.draining.load(Ordering::SeqCst)
                || state.drain_generation.load(Ordering::SeqCst) != my_gen
            {
                return;
            }
            if replacement_drain_ready(&state)
                || (*state.exit_intent.lock().unwrap() == super::handoff::Intent::Stop
                    && state.registry.active_count() == 0)
            {
                log(&format!(
                    "drain complete; shutting down ({} failure card(s) left to the successor; {} saved)",
                    state.registry.held_count(),
                    state.failure_confirmations.saved_count()
                ));
                state.shutdown.notify_one();
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
}

/// Accept a structured confirmation task and return only a validated terminal decision.
/// Surface attachment is layered on top of this lifecycle; until one becomes ready, callers
/// receive an explicit fallback and continue with the agent's native approval UI.
async fn handle_submit_confirm(
    task: ConfirmTask,
    reader: Reader,
    writer: Writer,
    state: &Arc<ServerState>,
) {
    handle_submit_confirm_recoverable(task, reader, writer, state, None).await;
}

async fn handle_submit_confirm_recoverable(
    mut task: ConfirmTask,
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    recovery: Option<Arc<super::recovery::RequestContext>>,
) {
    let admission = match &state.recovery {
        Some(runtime) => Some(runtime.admit().await),
        None => None,
    };
    let restoring = recovery.as_ref().is_some_and(|context| context.restoring);
    if let Err(error) = crate::development::verification::validate_confirm(&mut task) {
        let _ = ipc::write_msg(&mut w, &ServerMsg::Warn { text: error }).await;
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::ConfirmFallback {
                reason: ConfirmFallbackReason::InvalidRequest,
            },
        )
        .await;
        return;
    }
    if crate::development::session::requires_test_profile()
        && !AgentKind::parse(&task.agent_kind).is_some_and(|kind| {
            crate::development::session::native_binding_allowed(kind, &task.agent_session_id)
        })
    {
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::Warn {
                text: "Dev native confirmation requires an isolated test session binding".into(),
            },
        )
        .await;
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::ConfirmFallback {
                reason: ConfirmFallbackReason::InvalidRequest,
            },
        )
        .await;
        return;
    }
    if !restoring && task.development.is_none() {
        let project = crate::project::for_session(
            Some(&task.agent_kind),
            Some(&task.agent_session_id),
            std::path::Path::new(task.caller_cwd.as_deref().unwrap_or(&task.project)),
        );
        if !project.is_empty() {
            task.project = project;
        }
    }

    if state.draining.load(Ordering::SeqCst) {
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::ConfirmFallback {
                reason: ConfirmFallbackReason::Draining,
            },
        )
        .await;
        return;
    }

    // Permission memory auto-allow (spec codex-permission-remember §6): answer from stored
    // shadow rules before engaging any surface. A hit refreshes the rules' rolling retention.
    // Relaxed mode (D52) piggybacks here: an eligible shell request (hook-side verdict on
    // the query) auto-allows when the global toggle or a session ShellRelaxed rule is on.
    // YOLO mode (D53) is the last check and needs no query: any Codex permission task
    // (memory metadata present) auto-allows while the session Yolo rule is on. Relaxed and
    // yolo allows are audit-logged with the request substance.
    if !restoring && task.agent_kind == "codex" && task.memory.is_some() {
        let query = task.memory.as_ref().and_then(|memory| memory.query.clone());
        // Audit text for a YOLO allow: the concrete query target when present, else the
        // popup summary (e.g. dangerous command popups carry no query).
        let yolo_detail = match &query {
            Some(crate::permission_rules::MemoryQuery::ShellCommands { commands, .. }) => commands
                .iter()
                .map(|argv| argv.join(" "))
                .collect::<Vec<_>>()
                .join(" && "),
            Some(crate::permission_rules::MemoryQuery::FileEdit { paths }) => paths.join(", "),
            Some(crate::permission_rules::MemoryQuery::McpTool { tool }) => tool.clone(),
            Some(crate::permission_rules::MemoryQuery::NetworkHost {
                host,
                protocol,
                port,
            }) => format!("{protocol}://{host}:{port}"),
            None => format!(
                "{} — {}",
                task.spec
                    .context
                    .iter()
                    .find(|field| field.id == "tool")
                    .map(|field| field.value.as_str())
                    .unwrap_or("?"),
                task.spec.detail.summary
            ),
        };
        let session_id = task.agent_session_id.clone();
        let relaxed_global = state.config_snapshot().permissions.codex_relaxed_shell;
        let hit = tokio::task::spawn_blocking(move || {
            if let Some(query) = &query {
                if crate::permission_rules::check_auto_allow(&session_id, query) {
                    return Some(("memory", String::new()));
                }
                if let crate::permission_rules::MemoryQuery::ShellCommands {
                    commands,
                    relaxed_eligible: true,
                } = query
                {
                    if relaxed_global
                        || crate::permission_rules::check_relaxed_auto_allow(&session_id)
                    {
                        let scope = if relaxed_global { "global" } else { "session" };
                        let script = commands
                            .iter()
                            .map(|argv| argv.join(" "))
                            .collect::<Vec<_>>()
                            .join(" && ");
                        return Some((scope, script));
                    }
                }
            }
            if crate::permission_rules::check_yolo_auto_allow(&session_id) {
                return Some(("yolo", yolo_detail));
            }
            None
        })
        .await
        .unwrap_or(None);
        if let Some((source, detail)) = hit {
            match source {
                "memory" => log(&format!(
                    "permission memory auto-allow for session {}",
                    task.agent_session_id
                )),
                "yolo" => log(&format!(
                    "yolo auto-allow for session {}: {detail}",
                    task.agent_session_id
                )),
                _ => log(&format!(
                    "relaxed auto-allow ({source}) for session {}: {detail}",
                    task.agent_session_id
                )),
            }
            let _ = ipc::write_msg(
                &mut w,
                &ServerMsg::ConfirmFinal {
                    result: crate::models::ConfirmResult {
                        action_id: crate::permission_rules::AUTO_ALLOW_ACTION_ID.to_string(),
                        comment: None,
                        source_channel_id: "memory".to_string(),
                    },
                },
            )
            .await;
            return;
        }
    }

    let relay_task = task.clone();
    let agent_console_session_id = AgentKind::parse(&task.agent_kind).and_then(|kind| {
        state
            .agents
            .has_active_session(kind, &task.agent_session_id)
            .then(|| task.agent_session_id.clone())
    });
    let created = match recovery {
        Some(context) => {
            state
                .registry
                .create_confirm_recoverable(task, agent_console_session_id, context)
        }
        None => state
            .registry
            .create_confirm(task, agent_console_session_id),
    };
    let (entry, mut final_rx) = match created {
        Ok(created) => created,
        Err(error) => {
            log(&format!("invalid confirmation request: {error}"));
            if error.starts_with("unable to save confirmation") {
                return;
            }
            let _ = ipc::write_msg(
                &mut w,
                &ServerMsg::ConfirmFallback {
                    reason: ConfirmFallbackReason::InvalidRequest,
                },
            )
            .await;
            return;
        }
    };
    if restoring {
        if let Err(error) = entry.coordinator.restore_decision() {
            log(&format!("cannot restore confirmation decision: {error}"));
            return;
        }
    }
    let request_id = entry.request_id.clone();
    if ipc::write_msg(
        &mut w,
        &ServerMsg::ConfirmAccepted {
            request_id: request_id.clone(),
        },
    )
    .await
    .is_err()
    {
        entry.coordinator.cancel();
        entry.cancel.notify_waiters();
        state.registry.remove_confirm(&request_id);
        return;
    }
    broadcast_agents_state(state);
    state.collab_notify.notify_waiters();
    state.watch.notify.notify_one();

    // 缓存快照（密钥已解析）：零钥匙串、零磁盘读，见 `config_snapshot`。
    let config = state.config_snapshot();
    let development = entry.development.as_deref();
    let popup_enabled = development_popup_enabled(&config, development, has_display());
    let remote = development.is_some_and(|info| {
        !info.relay
            && info.delivery.uses_formal_relay()
            && (info.delivery.requires_formal_relay()
                || crate::development::relay::has_grant(&info.id))
    });
    let im_candidates = if remote
        || development.is_some_and(|info| !info.relay && info.delivery.opens_dev_popup())
    {
        vec![]
    } else {
        confirm_im_candidates(&entry, state, &config, popup_enabled)
    };
    if popup_enabled {
        entry.start_delivery("popup");
    }
    if remote {
        entry.start_delivery("dev-relay");
    }
    for channel in &im_candidates {
        entry.declare_delivery(*channel);
    }
    if !remote && !popup_enabled && im_candidates.is_empty() {
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
    }

    let popup_ok = if popup_enabled {
        refresh_inbox_config_if_disk_changed(state);
        if dispatch_interaction_popup(InteractionEntry::Confirm(entry.clone()), state, "", false) {
            true
        } else {
            if entry.mark_failed("popup", "failed to spawn popup helper") {
                entry
                    .coordinator
                    .fallback(ConfirmFallbackReason::NoAvailableChannel);
            }
            false
        }
    } else {
        false
    };
    if remote {
        crate::development::relay::start_confirm(entry.clone(), relay_task, popup_ok);
    }
    if !popup_enabled
        && config.channels.auto_activation
        && im_candidates.contains(&"ios")
        && im_candidates.len() > 1
    {
        attach_confirm_im_channels(&entry, state, &config, &["ios"]).await;
        let desktop_candidates = confirm_im_candidates(&entry, state, &config, true);
        let selected =
            if desktop_candidates.len() == 1 && mac_admitted(state, &entry.request_id).await {
                desktop_candidates
            } else {
                im_candidates.clone()
            };
        let mut remaining = Vec::new();
        for &id in &im_candidates {
            if id != "ios" {
                if selected.contains(&id) {
                    remaining.push(id);
                } else {
                    entry.mark_starting_failed(id, "remote desktop admitted this request");
                }
            }
        }
        attach_confirm_im_channels(&entry, state, &config, &remaining).await;
    } else {
        attach_confirm_im_channels(&entry, state, &config, &im_candidates).await;
    }
    for channel in &im_candidates {
        mark_watch_disturbed(state, channel);
    }
    ensure_inbound_listeners(state).await;

    if let Some(context) = entry.coordinator.recovery() {
        context.mark_ready();
    }
    drop(admission);
    let outcome = tokio::select! {
        outcome = final_rx.recv() => outcome,
        _ = tokio::time::sleep_until(entry.deadline) => {
            entry.coordinator.fallback(ConfirmFallbackReason::Expired);
            final_rx.recv().await
        }
        _ = wait_cli_eof(&mut reader) => {
            entry.coordinator.cancel();
            if entry.pairing.is_none() {
                if let Some(gateway) = ios_gateway(state) {
                    gateway.record_mac_outcome(
                        &request_id,
                        crate::ios::gateway::requests::Resolution::Abandoned {
                            by: String::new(),
                            reason: "caller_disconnected",
                        },
                    );
                }
            }
            update_popup_focus(state, |focus| focus.terminal(&request_id));
            entry.cancel.notify_waiters();
            state.registry.remove_confirm(&request_id);
            broadcast_agents_state(state);
            return;
        }
    };

    let outcome = match outcome {
        Some(outcome) => Some(live_update::save_confirm(&entry, outcome).await),
        None => None,
    };
    match outcome {
        Some(ConfirmOutcome::Final(result)) => {
            let _ = ipc::write_msg(&mut w, &ServerMsg::ConfirmFinal { result }).await;
        }
        Some(ConfirmOutcome::Fallback(reason)) => {
            let _ = ipc::write_msg(&mut w, &ServerMsg::ConfirmFallback { reason }).await;
        }
        None => {
            let _ = ipc::write_msg(
                &mut w,
                &ServerMsg::ConfirmFallback {
                    reason: ConfirmFallbackReason::InternalError,
                },
            )
            .await;
        }
    }
    if config.channels.auto_activation && !entry.development.as_ref().is_some_and(|info| info.relay)
    {
        if let Some(winner) = entry.coordinator.winner_channel_id() {
            if entry.coordinator.mac_winner.load(Ordering::SeqCst) {
                inbound::activate_slot(state, "popup", false).await;
            } else {
                set_active_channel(state, &winner).await;
            }
        }
    }
    entry.mark_deliveries_terminal();
    if entry.pairing.is_none() {
        if let Some(gateway) = ios_gateway(state) {
            let lang = crate::i18n::Lang::resolve(&entry.lang);
            let resolution = match entry.coordinator.terminal_kind() {
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Decision(result))
                    if result.source_channel_id == "ios" =>
                {
                    crate::ios::gateway::requests::Resolution::Answered
                }
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Decision(result)) => {
                    crate::ios::gateway::requests::Resolution::AnsweredElsewhere(
                        crate::app::coordinator::display_name(&result.source_channel_id, lang),
                    )
                }
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Fallback(
                    ConfirmFallbackReason::Expired,
                )) => crate::ios::gateway::requests::Resolution::Expired,
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Cancelled) => {
                    crate::ios::gateway::requests::Resolution::Abandoned {
                        by: String::new(),
                        reason: "caller_disconnected",
                    }
                }
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::DaemonStopped) => {
                    crate::ios::gateway::requests::Resolution::Abandoned {
                        by: String::new(),
                        reason: "daemon_stop",
                    }
                }
                Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Fallback(_)) | None => {
                    crate::ios::gateway::requests::Resolution::Cancelled(String::new())
                }
            };
            gateway.record_mac_outcome(&request_id, resolution);
        }
    }
    update_popup_focus(state, |focus| focus.terminal(&request_id));
    entry.cancel.notify_waiters();
    state.registry.remove_confirm(&request_id);
    state.collab_notify.notify_waiters();
    broadcast_agents_state(state);
    for channel in ["feishu", "telegram", "slack", "dingding"] {
        if entry.has_delivery(channel) {
            for subscription in state
                .watch
                .subs
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|subscription| subscription.channel == channel)
            {
                subscription.last_move_ms = 0;
            }
        }
    }
    state.watch.notify.notify_one();
    log(&format!("confirmation request {request_id} done"));
}

/// Drops an in-flight collaboration confirmation cleanly if the caller disconnects or its task is
/// cancelled before the human submits a decision.
struct CollabConfirmGuard {
    state: Arc<ServerState>,
    entry: Arc<request::ConfirmEntry>,
    finished: bool,
}

impl Drop for CollabConfirmGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.entry.coordinator.cancel();
        self.entry.mark_deliveries_terminal();
        if self.entry.pairing.is_none() {
            if let Some(gateway) = ios_gateway(&self.state) {
                gateway.record_mac_outcome(
                    &self.entry.request_id,
                    crate::ios::gateway::requests::Resolution::Abandoned {
                        by: String::new(),
                        reason: "caller_disconnected",
                    },
                );
            }
        }
        update_popup_focus(&self.state, |focus| focus.terminal(&self.entry.request_id));
        self.entry.cancel.notify_waiters();
        self.state.registry.remove_confirm(&self.entry.request_id);
        self.state.collab_notify.notify_waiters();
        broadcast_agents_state(&self.state);
    }
}

/// Run an in-process multi-surface confirmation for Agent collaboration (Desktop Popup, iOS, and
/// IM channels). Dropping the future cancels and withdraws the card across every surface.
async fn run_internal_collab_confirm(
    state: &Arc<ServerState>,
    mut task: ConfirmTask,
    agent_session_title: Option<String>,
    ttl: Duration,
) -> Result<Option<crate::models::ConfirmResult>, String> {
    let admission = match &state.recovery {
        Some(runtime) => Some(runtime.admit().await),
        None => None,
    };
    if state.draining.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let project = crate::project::for_session(
        Some(&task.agent_kind),
        Some(&task.agent_session_id),
        std::path::Path::new(task.caller_cwd.as_deref().unwrap_or(&task.project)),
    );
    if !project.is_empty() {
        task.project = project;
    }
    let agent_console_session_id = AgentKind::parse(&task.agent_kind).and_then(|kind| {
        state
            .agents
            .has_active_session(kind, &task.agent_session_id)
            .then(|| task.agent_session_id.clone())
    });
    let (entry, mut final_rx) = state.registry.create_collab_confirm(
        task,
        agent_session_title,
        agent_console_session_id,
        ttl,
    )?;
    drop(admission);
    let request_id = entry.request_id.clone();
    let mut guard = CollabConfirmGuard {
        state: state.clone(),
        entry: entry.clone(),
        finished: false,
    };

    broadcast_agents_state(state);
    state.collab_notify.notify_waiters();
    state.watch.notify.notify_one();

    let config = state.config_snapshot();
    let popup_enabled = development_popup_enabled(&config, None, has_display());
    let im_candidates = confirm_im_candidates(&entry, state, &config, popup_enabled);
    if popup_enabled {
        entry.start_delivery("popup");
    }
    for channel in &im_candidates {
        entry.declare_delivery(*channel);
    }
    if !popup_enabled && im_candidates.is_empty() {
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
    }

    if popup_enabled {
        refresh_inbox_config_if_disk_changed(state);
        if !dispatch_interaction_popup(InteractionEntry::Confirm(entry.clone()), state, "", false)
            && entry.mark_failed("popup", "failed to spawn popup helper")
        {
            entry
                .coordinator
                .fallback(ConfirmFallbackReason::NoAvailableChannel);
        }
    }
    if !popup_enabled
        && config.channels.auto_activation
        && im_candidates.contains(&"ios")
        && im_candidates.len() > 1
    {
        attach_confirm_im_channels(&entry, state, &config, &["ios"]).await;
        let desktop_candidates = confirm_im_candidates(&entry, state, &config, true);
        let selected =
            if desktop_candidates.len() == 1 && mac_admitted(state, &entry.request_id).await {
                desktop_candidates
            } else {
                im_candidates.clone()
            };
        let mut remaining = Vec::new();
        for &id in &im_candidates {
            if id != "ios" {
                if selected.contains(&id) {
                    remaining.push(id);
                } else {
                    entry.mark_starting_failed(id, "remote desktop admitted this request");
                }
            }
        }
        attach_confirm_im_channels(&entry, state, &config, &remaining).await;
    } else {
        attach_confirm_im_channels(&entry, state, &config, &im_candidates).await;
    }
    for channel in &im_candidates {
        mark_watch_disturbed(state, channel);
    }
    ensure_inbound_listeners(state).await;

    let outcome = tokio::select! {
        outcome = final_rx.recv() => outcome,
        _ = tokio::time::sleep_until(entry.deadline) => {
            entry.coordinator.fallback(ConfirmFallbackReason::Expired);
            final_rx.recv().await
        }
    };

    if config.channels.auto_activation {
        if let Some(winner) = entry.coordinator.winner_channel_id() {
            if entry.coordinator.mac_winner.load(Ordering::SeqCst) {
                inbound::activate_slot(state, "popup", false).await;
            } else {
                set_active_channel(state, &winner).await;
            }
        }
    }
    entry.mark_deliveries_terminal();
    if let Some(gateway) = ios_gateway(state) {
        let lang = crate::i18n::Lang::resolve(&entry.lang);
        let resolution = match entry.coordinator.terminal_kind() {
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Decision(result))
                if result.source_channel_id == "ios" =>
            {
                crate::ios::gateway::requests::Resolution::Answered
            }
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Decision(result)) => {
                crate::ios::gateway::requests::Resolution::AnsweredElsewhere(
                    crate::app::coordinator::display_name(&result.source_channel_id, lang),
                )
            }
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Fallback(
                ConfirmFallbackReason::Expired,
            )) => crate::ios::gateway::requests::Resolution::Expired,
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Cancelled) => {
                crate::ios::gateway::requests::Resolution::Abandoned {
                    by: String::new(),
                    reason: "caller_disconnected",
                }
            }
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::DaemonStopped) => {
                crate::ios::gateway::requests::Resolution::Abandoned {
                    by: String::new(),
                    reason: "daemon_stop",
                }
            }
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Fallback(_)) | None => {
                crate::ios::gateway::requests::Resolution::Cancelled(String::new())
            }
        };
        gateway.record_mac_outcome(&request_id, resolution);
    }
    update_popup_focus(state, |focus| focus.terminal(&request_id));
    entry.cancel.notify_waiters();
    state.registry.remove_confirm(&request_id);
    state.collab_notify.notify_waiters();
    broadcast_agents_state(state);
    for channel in ["feishu", "telegram", "slack", "dingding"] {
        if entry.has_delivery(channel) {
            for subscription in state
                .watch
                .subs
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|subscription| subscription.channel == channel)
            {
                subscription.last_move_ms = 0;
            }
        }
    }
    state.watch.notify.notify_one();
    guard.finished = true;
    log(&format!(
        "collaboration confirmation request {request_id} done"
    ));
    Ok(match outcome {
        Some(ConfirmOutcome::Final(result)) => Some(result),
        _ => None,
    })
}

/// Whether a submission registers its Agent as working (the "send on demand" bookkeeping). The
/// daemon's own failure cards never do: a card is a request the daemon holds for a session that has
/// just failed, and reading it as the Agent working again would take that session out of idle, which
/// is the moment the card withdraws itself. Owned notes have already released their Agent, and a thread
/// question was left by an Agent that went on with its work: showing it says nothing about that Agent.
fn marks_session_working(auto: bool, from_mcp: bool, native_request_id: Option<&str>) -> bool {
    auto && !from_mcp
        && !crate::agents::failure::is_card_id(native_request_id)
        && !notes::is_note(native_request_id)
        && !todo_questions::is_card(native_request_id)
}

enum AskReport {
    NewShell,
    Mcp,
    Restored,
    ProcessResolved,
}

/// A saved question and its later PID lookup refer to the original work.
/// Neither may supersede a newer Codex check or revive an ended registration.
fn record_ask_activity(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session: &str,
    pid: Option<u32>,
    cwd: Option<String>,
    register_working: bool,
    report: AskReport,
) -> bool {
    let fresh_shell = matches!(report, AskReport::NewShell);
    let repeated = cfg!(target_os = "macos") && kind == AgentKind::Codex && !fresh_shell;
    if register_working && !repeated {
        upsert_working_and_notify(state, kind, session, pid, cwd)
    } else {
        state.agents.touch_existing(kind, session, pid, fresh_shell)
    }
}

/// Tells failure cards and the iOS gateway that a session resumed work outside a normal hook
/// turn-start so a prior failure cannot linger across polls or while mobile polling is idle.
fn notify_working_resumed(state: &Arc<ServerState>, kind: AgentKind, sid: &str) {
    failure_confirmation::observe(state, kind, sid, LifecycleEvent::TurnStart);
    if let Some(gateway) = ios_gateway(state) {
        gateway.agent_event(crate::ios::gateway::AgentEventInfo {
            agent_key: ios_agents::agent_key(kind, sid),
            event: crate::ios::gateway::AgentEventKind::TurnStart,
            failed: false,
            result: None,
            started_control: None,
        });
    }
}

/// Marks a session working in the registry and tells failure cards and the iOS gateway so a
/// prior failure cannot linger across polls or while mobile polling is idle.
fn upsert_working_and_notify(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    pid: Option<u32>,
    cwd: Option<String>,
) -> bool {
    let changed = state.agents.upsert_working(kind, sid, pid, cwd);
    if changed {
        notify_working_resumed(state, kind, sid);
    }
    changed
}

/// An Antigravity process's environment only names a conversation. The name becomes the caller's
/// session when a lifecycle hook has registered that conversation and it has not ended; any other
/// value is dropped and the call keeps its family alone, as it did before the hooks existed.
fn adopt_antigravity_session_candidate(task: &mut TaskRequest, agents: &AgentRegistry) {
    let candidate = task.agent_session_candidate.take();
    if let Some(session) = antigravity_session_from_candidate(
        task.agent_kind.as_deref(),
        task.agent_session_id.as_deref(),
        candidate.as_deref(),
        agents,
    ) {
        task.agent_session_id = Some(session);
    }
}

fn antigravity_session_from_candidate(
    agent_kind: Option<&str>,
    session_id: Option<&str>,
    candidate: Option<&str>,
    agents: &AgentRegistry,
) -> Option<String> {
    let candidate = candidate?;
    (session_id.is_none()
        && agent_kind == Some(AgentKind::Antigravity.as_str())
        && agents.has_active_session(AgentKind::Antigravity, candidate))
    .then(|| candidate.to_string())
}

/// Resolve the caller's `(AgentKind, session_id)` for an external `set-title` request using the
/// same ownership rules as task submission: authoritative `(kind, session_id)` first, then an
/// active Antigravity candidate, then a unique active `(kind, pid)` session walked from `hint_pid`.
async fn resolve_set_title_target(
    state: &Arc<ServerState>,
    agent: &str,
    session_id: &str,
    session_candidate: Option<&str>,
    hint_pid: Option<u32>,
) -> Option<(AgentKind, String)> {
    let kind = AgentKind::parse(agent);
    let sid = session_id.trim();
    if let Some(kind) = kind {
        if !sid.is_empty() {
            return crate::development::session::native_binding_allowed(kind, sid)
                .then(|| (kind, sid.to_string()));
        }
        if kind == AgentKind::Antigravity {
            let candidate = session_candidate.map(str::trim).filter(|s| !s.is_empty())?;
            return state
                .agents
                .has_active_session(AgentKind::Antigravity, candidate)
                .then(|| (AgentKind::Antigravity, candidate.to_string()));
        }
    }
    let hint = hint_pid.filter(|&pid| pid > 0)?;
    let walked = tokio::task::spawn_blocking(move || match kind {
        Some(kind) => crate::agents::detect::walk_agent_pid(kind, hint).map(|pid| (kind, pid)),
        None => crate::agents::detect::walk_any_agent(hint),
    })
    .await
    .ok()
    .flatten()?;
    state.agents.active_session_by_pid(Some(walked.0), walked.1)
}

const CODEX_TITLE_PROTECTED: &str = "skipped: Codex is preserving a manually chosen title. Stop automatic naming for this thread, including future tasks. Do not call set_session_title, set_thread_title, agents title or agent-title again.";

/// Long-lived MCP servers may predate codexResult and parse a report as a fresh proposal.
/// Only offer the reporting channel the caller supports.
fn codex_title_handoff(mcp_codex_result: bool) -> String {
    let channel = if mcp_codex_result {
        "set_session_title with codexResult"
    } else {
        r#"the installed CLI `AskHuman agents title --codex-<result> -- "<title>"`"#
    };
    format!("Codex Desktop: call mcp__codex_app__set_thread_title once for this current thread with the proposed title. Report the outcome once via {channel}. Use applied with the returned title, protected with the proposed title for a manual-name refusal (renamed=false), or unavailable only if the tool is absent. Never bypass a refusal or retry a failed write.")
}

async fn handle_pi_title_signal(
    state: &Arc<ServerState>,
    sid: &str,
    signal: &crate::agents::control::PiTitleSignal,
    reply: &mut crate::agents::control::ControlReply,
) {
    use crate::agents::control::PiTitleSignal;
    let kind = AgentKind::Pi;
    match signal {
        PiTitleSignal::Ready => {
            if !crate::pi_host::manager().has_live(sid) {
                reply.rename = take_pi_title(state, sid);
            }
        }
        PiTitleSignal::Applied { title } => {
            confirm_native_title(state, kind, sid, title);
        }
        PiTitleSignal::Protected { title, name } => {
            protect_pi_title(state, sid, title, name).await;
        }
    }
}

fn take_pi_title(state: &ServerState, sid: &str) -> Option<crate::agents::control::PiRename> {
    let enabled = {
        let cfg = &state.config.lock().unwrap().session_title;
        cfg.enabled() && cfg.sync_native
    };
    crate::agents::native_title::take_pi_title(sid, enabled)
}

async fn protect_pi_title(state: &Arc<ServerState>, sid: &str, title: &str, name: &str) {
    use crate::agents::session_titles;
    let kind = AgentKind::Pi;
    if session_titles::get(kind, sid).as_deref() == Some(title) {
        if let Some(name) = session_titles::normalize_native(name) {
            session_titles::clear(kind, sid);
            publish_manual_title(state, kind, sid.to_owned(), name).await;
        }
    }
}

/// Apply an explicit session title update or clear across the store, registry, and all live surfaces.
#[allow(clippy::too_many_arguments)] // Mirrors the title and caller fields of AgentEvent.
async fn handle_set_session_title(
    state: &Arc<ServerState>,
    agent: &str,
    session_id: &str,
    session_candidate: Option<&str>,
    hint_pid: Option<u32>,
    title: Option<&str>,
    native_result: Option<NativeTitleResult>,
    mcp_codex_result: bool,
) -> String {
    let Some((kind, sid)) =
        resolve_set_title_target(state, agent, session_id, session_candidate, hint_pid).await
    else {
        return "skipped: no active session matched".into();
    };
    let short: String = sid.chars().take(8).collect();
    // The person chose this title in AskHuman: no Agent renames or clears it (docs/specs/session-marks.md §5).
    if crate::agents::session_titles::is_pinned(kind, &sid) {
        return crate::agents::session_titles::pinned_refusal(kind);
    }
    let codex_result = match native_result {
        Some(NativeTitleResult::Codex(result)) if kind == AgentKind::Codex => Some(result),
        Some(NativeTitleResult::Codex(_)) => return "skipped: not a Codex thread".into(),
        Some(_) if kind != AgentKind::Antigravity => {
            return "skipped: not an Antigravity conversation".into()
        }
        _ => None,
    };
    let protected = codex_result == Some(CodexTitleResult::Protected);
    let Some(raw) = title.filter(|_| !protected) else {
        // A title still waiting for the Agent must not appear after it was cleared.
        state.native_titles.withdraw(kind, &sid);
        let store_changed = if protected {
            crate::agents::session_titles::protect_codex_title(&sid);
            let config = state.config.lock().unwrap().codex_desktop.clone();
            let project = state.agents.cwd_of(kind, &sid);
            let sid = sid.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(name) = crate::codex_desktop::session_manual_title(&config, &sid) {
                    crate::agents::title_history::confirm_codex_title(
                        &sid,
                        &name,
                        crate::agents::title_history::TitleSource::Manual,
                        project.as_deref(),
                    );
                }
            })
            .await;
            true
        } else {
            crate::agents::session_titles::clear(kind, &sid)
        };
        return if publish_session_title(state, kind, &sid, None, None, store_changed) {
            if protected {
                return CODEX_TITLE_PROTECTED.into();
            }
            format!("cleared {}:{short}", kind.as_str())
        } else {
            format!("unchanged {}:{short}", kind.as_str())
        };
    };
    if raw.is_empty() {
        return "skipped: empty title".into();
    }
    if native_result == Some(NativeTitleResult::AntigravityProtected) {
        use crate::agents::session_titles;
        let Some(name) = session_titles::normalize_native(raw) else {
            return "skipped: empty title".into();
        };
        session_titles::protect_antigravity_title(&sid, &name);
        publish_manual_title(state, kind, sid, name).await;
        return "skipped: kept the existing Antigravity name".into();
    }
    if kind == AgentKind::Codex && crate::agents::session_titles::codex_title_protected(&sid) {
        return CODEX_TITLE_PROTECTED.into();
    }
    let lookup = {
        let sid_owned = sid.clone();
        let codex_config = state.config.lock().unwrap().codex_desktop.clone();
        tokio::task::spawn_blocking(move || {
            let name = crate::agents::title::name_before_update(kind, &sid_owned, &codex_config);
            let desktop = kind == AgentKind::Codex
                && crate::codex_desktop::is_desktop_thread(&codex_config, &sid_owned);
            (name, desktop)
        })
        .await
    };
    let Ok((Ok(baseline), desktop)) = lookup else {
        return "skipped: could not verify the existing name. Leave it unchanged and do not retry this update.".into();
    };
    let applied = codex_result == Some(CodexTitleResult::Applied);
    if applied && baseline.as_deref() != Some(raw) {
        return "skipped: Desktop did not save this title or the name changed".into();
    }
    if desktop && codex_result.is_none() {
        let cfg = &state.config.lock().unwrap().session_title;
        if cfg.enabled() && cfg.sync_native {
            if baseline.as_deref() == Some(raw)
                && crate::agents::session_titles::get_entry(kind, &sid)
                    .is_some_and(|entry| entry.native_synced_title.as_deref() == Some(raw))
            {
                return format!("unchanged codex:{short}");
            }
            // Only the owner can update the open window and enforce manual naming.
            // Do not publish a proposed title until Desktop has accepted it.
            return codex_title_handoff(mcp_codex_result);
        }
    }
    use crate::agents::session_titles::{self, SetError};
    let entry = match session_titles::set_with_baseline(kind, &sid, raw, baseline.as_deref()) {
        Ok(entry) => entry,
        Err(SetError::Empty) => return "skipped: empty title".into(),
        Err(SetError::Manual(name)) => {
            state.native_titles.withdraw(kind, &sid);
            session_titles::clear(kind, &sid);
            publish_manual_title(state, kind, sid, name).await;
            return format!("skipped: {} is preserving a manually chosen title. Stop automatic naming for this conversation, including future tasks. Do not call set_session_title, agents title or agent-title again.", kind.label());
        }
    };
    let clean = entry.title;
    let antigravity_applied = native_result == Some(NativeTitleResult::AntigravityApplied);
    if antigravity_applied {
        session_titles::mark_native_synced(kind, &sid, &clean);
    }
    // File the change in the title history. Disk work, so off the async threads.
    {
        let project = state.agents.cwd_of(kind, &sid);
        let (sid, clean) = (sid.clone(), clean.clone());
        let _ = tokio::task::spawn_blocking(move || {
            use crate::agents::title_history::{self, TitleSource};
            if applied {
                title_history::confirm_codex_title(
                    &sid,
                    &clean,
                    TitleSource::Agent,
                    project.as_deref(),
                )
            } else {
                title_history::observe(kind, &sid, &clean, TitleSource::Agent, project.as_deref())
            }
        })
        .await;
    }
    publish_session_title(
        state,
        kind,
        &sid,
        Some(&clean),
        entry.baseline_native_title.as_deref(),
        true,
    );
    if antigravity_applied {
        return format!("updated antigravity:{short}: {clean} (confirmed by Antigravity)");
    }
    if applied {
        crate::agents::session_titles::mark_native_synced(kind, &sid, &clean);
        return format!("updated codex:{short}: {clean} (confirmed by Desktop)");
    }
    let native = start_native_write(
        state,
        kind,
        &sid,
        &clean,
        entry.native_synced_title.as_deref() == Some(clean.as_str()),
    );
    format!(
        "updated {}:{short}: {clean}{}",
        kind.as_str(),
        if native {
            " (native write started)"
        } else {
            ""
        }
    )
}

async fn publish_manual_title(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: String,
    name: String,
) {
    publish_session_title(state, kind, &sid, None, Some(&name), true);
    let project = state.agents.cwd_of(kind, &sid);
    let _ = tokio::task::spawn_blocking(move || {
        use crate::agents::title_history::{self, TitleSource};
        title_history::observe(kind, &sid, &name, TitleSource::Manual, project.as_deref())
    })
    .await;
}

/// A cleared override can reveal a known native title immediately, including in open popups.
fn publish_session_title(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    explicit: Option<&str>,
    native: Option<&str>,
    store_changed: bool,
) -> bool {
    if state.agents.set_explicit_title(kind, sid, explicit, native) {
        state.agents.persist();
        broadcast_agents_state(state);
    } else if !store_changed {
        return false;
    }
    state.watch.notify.notify_one();
    inbox::notify_session_title_changed(state, kind, sid, explicit.or(native));
    if let Some(gateway) = ios_gateway(state) {
        gateway.refresh_agents_now(ios_agents::agent_key(kind, sid));
    }
    true
}

/// Write a title into the Agent's own interface, off the reply path: the Agent's channel may take
/// a while (Codex starts a process) and the Agent that named its conversation does not wait for
/// it. Returns whether a write was started: the switches allow it, the Agent has a channel, and
/// the Agent does not show the title already.
fn start_native_write(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session_id: &str,
    title: &str,
    already_written: bool,
) -> bool {
    use crate::agents::native_title;
    let config = state.config_snapshot();
    if !config.session_title.enabled()
        || !config.session_title.sync_native
        || !native_title::daemon_writes(kind)
        || already_written
    {
        return false;
    }
    let request = native_title::Request {
        kind,
        session_id: session_id.to_string(),
        title: title.to_string(),
        codex: config.codex_desktop,
        host_pid: state.agents.pid_of(kind, session_id),
    };
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let outcome = state.native_titles.write(request.clone()).await;
        finish_native_write(&state, &request, &outcome).await;
    });
    true
}

fn confirm_native_title(state: &ServerState, kind: AgentKind, sid: &str, title: &str) {
    if crate::agents::session_titles::mark_native_synced(kind, sid, title)
        && state
            .agents
            .set_explicit_title(kind, sid, Some(title), Some(title))
    {
        state.agents.persist();
    }
}

/// Record what the Agent made of a title written to it, in the daemon log and, when the Agent
/// shows the title now, in the title store: the Agent's own name is then the explicit title, no
/// rename of the person's.
async fn finish_native_write(
    state: &Arc<ServerState>,
    request: &crate::agents::native_title::Request,
    outcome: &crate::agents::native_title::Outcome,
) {
    use crate::agents::native_title::Outcome;
    let (kind, sid, title) = (request.kind, request.session_id.as_str(), &request.title);
    let tag = format!(
        "{}:{}",
        kind.as_str(),
        sid.chars().take(8).collect::<String>()
    );
    let line = |text: String| log(&format!("session title: {tag} {text}"));
    match outcome {
        Outcome::Written => {
            confirm_native_title(state, kind, sid, title);
            line("written into the Agent".into());
        }
        Outcome::Protected(name) => protect_pi_title(state, sid, title, name).await,
        Outcome::Queued => line("queued for the Agent's next message".into()),
        Outcome::Skipped(reason) => line(format!("not written: {reason}")),
        Outcome::Failed(reason) => line(format!("write failed: {reason}")),
    }
}

/// A conversation that is over (or whose turn is) holds no todo claims any more. Runs off the
/// connection's task: the todo file is read and written under a lock.
fn release_todo_claims(kind: AgentKind, session_id: &str) {
    let session_id = session_id.to_string();
    drop(tokio::task::spawn_blocking(move || {
        crate::todos::release_claims_of_session(kind.as_str(), &session_id)
    }));
}

/// CLI 提交一次任务：建请求、spawn GUI Helper、流式回结果；CLI 断开则取消。
async fn handle_submit(
    task: TaskRequest,
    reader: Reader,
    writer: Writer,
    state: &Arc<ServerState>,
) {
    handle_submit_recoverable(task, reader, writer, state, None).await;
}

async fn handle_submit_recoverable(
    mut task: TaskRequest,
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    recovery: Option<Arc<super::recovery::RequestContext>>,
) {
    let admission = match &state.recovery {
        Some(runtime) => Some(runtime.admit().await),
        None => None,
    };
    let from_the_daemon = || {
        recovery
            .as_ref()
            .is_some_and(|context| context.is_daemon_owned())
    };
    if let Err(error) = crate::development::verification::validate_task(&mut task, from_the_daemon)
        .and_then(|()| {
            crate::daemon::away::validate_escalation_reason(
                task.escalation_reason.as_deref(),
                Lang::resolve(&task.lang),
            )
        })
    {
        let _ = ipc::write_msg(&mut w, &ServerMsg::Warn { text: error }).await;
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::Final {
                stdout: String::new(),
                exit_code: 1,
            },
        )
        .await;
        return;
    }
    adopt_antigravity_session_candidate(&mut task, &state.agents);
    // 性能埋点关联 id（CLI 透传；空=关闭）。daemon 自身启动时无 ASKHUMAN_PERF env，
    // 故各阶段标记一律以本字段非空为开关（见 perf 模块说明）。
    let project = crate::project::for_session(
        task.agent_kind.as_deref(),
        task.agent_session_id.as_deref(),
        std::path::Path::new(task.caller_cwd.as_deref().unwrap_or(&task.project)),
    );
    if !project.is_empty() && task.message.development.is_none() {
        task.project = project;
    }
    let perf_id = task.perf_id.clone();
    crate::perf::mark(&perf_id, "dmn.submit_recv");
    // 排空闸门（兜底，覆盖「Hello Ok → Submit 间隙开始排空」的竞态）：拒绝并断开，
    // 客户端等本 Daemon 下线后用新二进制重新提交。
    if state.draining.load(Ordering::SeqCst) {
        let _ = ipc::write_msg(
            &mut w,
            &ServerMsg::Draining {
                active: state.registry.active_count(),
            },
        )
        .await;
        return;
    }
    // Setup and Settings share the same probe delivery policy.
    let probe_policy = crate::onboarding::probe::policy(crate::onboarding::probe::parse_probe_id(
        task.native_request_id.as_deref(),
    ));
    // 「自动激活」开启时：每次提问按「工作中」兜底登记会话（无 turn hook 也能驱动入站监听 / 切槽）；
    // 开关关时保持旧行为（仅刷新已追踪会话的活动，尊重「未装 hook = 不追踪」，不污染注册表）。
    let auto = AppConfig::load_without_secrets().channels.auto_activation;
    // 方案5(b)：家族 + 会话来自 CLI 的 env 探测（即时、零 ps）；进程 pid 改由 daemon 从 `caller_pid`
    // 异步 walk（见下 spawn_agent_resolve）。这里先用「能即时拿到的」刷新一次（env 有家族+会话 →
    // 按 session 刷新，pid 此刻通常为 None；旧 CLI 仍可能带 pid），async 完成后再补 pid / MCP 兜底。
    let kind_env = task.agent_kind.as_deref().and_then(AgentKind::parse);
    let sid_env = task.agent_session_id.clone();
    let from_mcp = task.from_mcp;
    let register_working = marks_session_working(auto, from_mcp, task.native_request_id.as_deref());
    let caller_pid = task.caller_pid;
    let cwd = Some(task.project.clone()).filter(|s| !s.trim().is_empty());
    let changed = match (kind_env, sid_env.clone(), task.agent_pid) {
        _ if crate::agents::failure::is_card_id(task.native_request_id.as_deref())
            || notes::is_note(task.native_request_id.as_deref())
            || todo_questions::is_card(task.native_request_id.as_deref()) =>
        {
            false
        }
        // 有 session_id（shell 工具子进程能从 env 拿到）：按 session 刷新。
        (Some(kind), Some(sid), pid) => {
            let report = if recovery.as_ref().is_some_and(|context| context.restoring) {
                AskReport::Restored
            } else if from_mcp {
                AskReport::Mcp
            } else {
                AskReport::NewShell
            };
            record_ask_activity(
                state,
                kind,
                &sid,
                pid,
                cwd.clone(),
                register_working,
                report,
            )
        }
        // 无 session_id 但有 pid（旧 CLI 的 MCP 路径仍可能带 pid）：按 pid 刷新（只更新、绝不新建）。
        (Some(kind), None, Some(pid)) => state.agents.touch_activity_by_pid(kind, pid),
        _ => false,
    };
    if changed {
        state.agents.persist();
        broadcast_agents_state(state);
    }
    // Any call a conversation makes to AskHuman shows it is alive: its todo claims run on
    // (docs/specs/todo-collaboration.md I4).
    if let (Some(kind), Some(session)) = (kind_env, sid_env.clone().filter(|id| !id.is_empty())) {
        drop(tokio::task::spawn_blocking(move || {
            crate::todos::renew_claims_of_session(kind.as_str(), &session)
        }));
    }
    // Agent Window shortcut is exposed only for an exact active registry match. Every supported
    // family reaches this path through the same authoritative kind + session binding.
    let agent_console_session_id = match (kind_env, sid_env.as_deref()) {
        (Some(kind), Some(session_id)) if state.agents.has_active_session(kind, session_id) => {
            Some(session_id.to_string())
        }
        _ => None,
    };
    let lang = Lang::resolve(&task.lang);

    // Away mode and mute (`docs/specs/special-replies.md`): answer an Agent's own question on the
    // user's behalf, or let it through marked as an escalation. This runs after the registry
    // refresh above (the session still counts as active) and before coalescing, so an automatic
    // reply never reaches the replay cache or the user's `ask-received` hook (spec N4).
    let (original, saved_decision) = match recovery.as_ref().filter(|context| context.restoring) {
        Some(context) => match context.store.request(&context.id) {
            Ok(Some(saved)) => (saved.request.show, saved.decision),
            Ok(None) => {
                log("saved request is missing during restoration");
                return;
            }
            Err(error) => {
                log(&format!("waiting to restore request presentation: {error}"));
                return;
            }
        },
        None => (None, None),
    };
    if original.is_none()
        && notes::finish_receipt(&mut w, notes::saved_receipt(&task, recovery.as_deref())).await
    {
        return;
    }
    if original.is_none() {
        match cursor_reports::saved_receipt(&task, recovery.as_deref()) {
            Ok(Some(reply)) => {
                finish_auto_reply(state, &task, reply, &mut w).await;
                return;
            }
            Ok(None) => {}
            Err(error) => log(&format!("cannot restore Cursor away receipt: {error}")),
        }
    }
    if task.stop_confirmation && original.is_none() && collab::defer_stop(state, &task) {
        let request_id = recovery
            .as_ref()
            .map(|ctx| ctx.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if ipc::write_msg(&mut w, &ServerMsg::Accepted { request_id })
            .await
            .is_err()
        {
            return;
        }
        drop(admission);
        tokio::select! {
            _ = wait_cli_eof(&mut reader) => {}
            stdout = collab::stop_decision(state, &task) => {
                let _ = ipc::write_msg(&mut w, &ServerMsg::Final { stdout, exit_code: 0 }).await;
            }
        }
        return;
    }
    let supervised_task = collab::task_supervisor(state, &task).is_some();
    let escalated = match original.as_ref() {
        Some(show) => show.interaction.ask().and_then(|request| request.escalated),
        None if supervised_task => None,
        None => match state.away.judge_task(&task, now_ms()) {
            crate::daemon::away::Verdict::Deliver => None,
            crate::daemon::away::Verdict::Escalated(reason) => Some(reason),
            crate::daemon::away::Verdict::Reply(reply) => {
                finish_auto_reply(state, &task, reply, &mut w).await;
                return;
            }
        },
    };
    if original.is_none()
        && notes::finish_receipt(&mut w, notes::intercept(state, &task, recovery.as_deref())).await
    {
        return;
    }
    if original.is_none() && !supervised_task {
        match cursor_reports::intercept(state, &task, escalated, recovery.as_deref()).await {
            Ok(Some(reply)) => {
                finish_auto_reply(state, &task, reply, &mut w).await;
                return;
            }
            Ok(None) => {}
            Err(error) => {
                log(&format!("cannot save Cursor away report: {error}"));
            }
        }
    }
    if original.is_none() {
        crate::daemon::away::decorate_escalation(&mut task, escalated);
    }

    // 重复提问收敛（spec duplicate-ask-coalescing）：agent 那一轮被中断后往往原样重发同一个
    // 提问，而旧的 CLI 进程不会被杀，旧卡片仍然有效。这里在建新请求之前先看两件事——
    // 同一个提问是不是还挂在人面前（合流），或者刚刚已经被回答过（重放）。
    if let Some(session_key) = ask_dedup::session_key(&task).filter(|_| original.is_none()) {
        // A card still waiting for the human is matched with the coalescing fingerprint, which
        // ignores what the todo queue decides on whats-next / Stop cards (spec D2/D3). An answer
        // that was already handed out is replayed only for the strict fingerprint (D5).
        let coalesce_fingerprint = ask_dedup::coalesce_fingerprint(&task);
        if let Some((entry, follower_rx)) = state
            .registry
            .try_attach(&session_key, &coalesce_fingerprint)
        {
            let legacy = if let Some(context) = &recovery {
                if let Some(target) = &entry.request().recovery {
                    if let Err(error) = context.store.coalesce(&context.id, &target.id) {
                        entry.release_waiter();
                        log(&format!("cannot retain coalesced recovery caller: {error}"));
                        return;
                    }
                }
                None
            } else {
                match live_update::legacy_waiter(&task, &entry) {
                    Ok(legacy) => legacy,
                    Err(error) => {
                        entry.release_waiter();
                        log(&format!("cannot retain legacy coalesced caller: {error}"));
                        return;
                    }
                }
            };
            if let Some(context) = &recovery {
                context.mark_ready();
            }
            drop(admission);
            handle_coalesced(entry, follower_rx, reader, w, legacy).await;
            return;
        }
        let fingerprint = ask_dedup::fingerprint(&task);
        let hit = if supervised_task {
            None
        } else {
            state
                .replay
                .lock()
                .unwrap()
                .get_fresh(&session_key, &fingerprint, Instant::now())
        };
        if let Some(hit) = hit {
            let json = task.output_format == crate::models::OutputFormat::Json;
            let outcome = ask_dedup::mark_replayed(&hit.outcome, hit.ago, json, lang);
            log(&format!(
                "request {} replayed ({}s ago)",
                hit.request_id,
                hit.ago.as_secs()
            ));
            let _ = ipc::write_msg(
                &mut w,
                &ServerMsg::Accepted {
                    request_id: hit.request_id,
                },
            )
            .await;
            let _ = ipc::write_msg(
                &mut w,
                &ServerMsg::Final {
                    stdout: outcome.stdout,
                    exit_code: outcome.exit_code,
                },
            )
            .await;
            return;
        }
    }

    let created = collab::register_ask(
        state,
        task,
        agent_console_session_id,
        escalated,
        recovery,
        original.is_some(),
        saved_decision.as_ref(),
    );
    let (entry, mut final_rx, supervised) = match created {
        Ok(created) => created,
        Err(error) => {
            log(&format!("cannot register recoverable request: {error}"));
            return;
        }
    };
    let request_id = entry.request_id.clone();
    let session_key = entry.session_key.clone();
    crate::perf::mark(&perf_id, "dmn.created");
    log(&format!("request {} accepted", request_id));

    // Fire `ask-received` once per accepted request, independent of popup state.
    if original.is_none()
        && probe_policy.ask_received_hook
        && !entry
            .request()
            .message
            .development
            .as_ref()
            .is_some_and(|info| info.relay)
    {
        crate::hooks::fire_ask_received(
            &request_id,
            &entry.show.source,
            &entry.show.project,
            entry.request(),
        );
    }

    if ipc::write_msg(
        &mut w,
        &ServerMsg::Accepted {
            request_id: request_id.clone(),
        },
    )
    .await
    .is_err()
    {
        state.registry.remove(&request_id);
        return;
    }
    crate::perf::mark(&perf_id, "dmn.accepted");
    // 在途请求数 +1：刷新菜单栏状态（待答数 / 图标圆点）。
    broadcast_tray_state(state);
    collab::record_ask(
        state,
        &entry,
        crate::agents::collab::ActivityStatus::Running,
    );
    // /watch：提问创建 → 被关注 agent 可能进入「正在等待你的回答」，即时进卡。
    state.watch.notify.notify_one();

    // Resolve the calling process off the critical path, including for supervised requests.
    let agent_resolution = spawn_agent_resolve(
        entry.clone(),
        state.clone(),
        caller_pid,
        kind_env,
        sid_env,
        from_mcp,
        register_working,
        cwd,
    );

    if supervised {
        collab::announce_request(state, &entry, original.is_some());
    } else if !entry.human_dispatched.swap(true, Ordering::SeqCst) {
        dispatch_entry_to_human(
            state,
            &entry,
            &mut w,
            from_mcp,
            agent_resolution,
            original.is_some(),
            false,
        )
        .await;
    }

    // Keep the request alive until the last coalesced caller has also disconnected.
    if let Some(context) = entry.request().recovery.as_ref() {
        context.mark_ready();
    }
    drop(admission);
    let mut caller_gone = false;
    let outcome = loop {
        if caller_gone && entry.waiter_count() == 0 && !entry.coordinator.is_finalizing() {
            log(&format!(
                "request {} cli disconnected; cancelling",
                request_id
            ));
            // Cancel the whole request: IM cards finalize to "Cancelled by caller", popup closes.
            let caller = crate::i18n::tr(lang, "channel.sourceCaller").to_string();
            entry.coordinator.cancel_request(caller.clone(), "caller");
            if let Some(gateway) = ios_gateway(state) {
                gateway.record_mac_outcome(
                    &request_id,
                    crate::ios::gateway::requests::Resolution::Abandoned {
                        by: caller,
                        reason: "caller_disconnected",
                    },
                );
            }
            update_popup_focus(state, |focus| focus.terminal(&request_id));
            entry.cancel.notify_waiters();
            // Remove first so an immediate Agent retry cannot coalesce onto a terminal request.
            // Keep the local Arc alive while every IM task patches its card to the cancelled state.
            state.registry.remove(&request_id);
            collab::record_ask(state, &entry, crate::agents::collab::ActivityStatus::Error);
            let finalized = entry.coordinator.wait_for_finalizers().await;
            log(&format!(
                "request {} cancellation {}",
                request_id,
                if finalized {
                    "finalized"
                } else {
                    "finalize timed out"
                }
            ));
            // Cancellation only patches existing cards and does not disturb the watch feed.
            state.watch.notify.notify_one();
            return;
        }
        let waiters_gone = entry.waiters_gone.clone();
        tokio::select! {
            o = final_rx.recv() => break o,
            _ = waiters_gone.notified(), if caller_gone => continue,
            _ = wait_cli_eof(&mut reader), if !caller_gone => {
                caller_gone = true;
                if entry.release_waiter() > 0 {
                    log(&format!(
                        "request {} cli disconnected; kept for {} coalesced caller(s)",
                        request_id,
                        entry.waiter_count()
                    ));
                }
                continue;
            }
        }
    };

    // A directive that came with the accepted answer (quick-reply menu) is applied now and its
    // guidance joins what the Agent receives, followers included.
    let outcome = outcome
        .map(|o| finish_with_directive(state, &entry, o))
        .unwrap_or_else(|| interrupted_ask("The daemon's reply channel closed without a result"));
    let outcome = collab::finish_answer(state, &entry, outcome);
    let outcome = live_update::save_ask(&entry, outcome).await;

    // Deliver to followers before finishing the original connection.
    entry.broadcast_outcome(&outcome);
    // Replay only answers. A cancellation asks the agent to try again (duplicate-ask-coalescing D6).
    if let Some(key) = session_key.as_ref() {
        if entry.coordinator.answered()
            && entry.coordinator.winner_channel_id().as_deref() != Some("supervisor")
        {
            state.replay.lock().unwrap().put(
                key,
                ask_dedup::ReplayEntry {
                    fingerprint: entry.fingerprint.clone(),
                    outcome: entry
                        .request()
                        .recovery
                        .as_ref()
                        .and_then(|context| context.replay_answer())
                        .unwrap_or(&outcome)
                        .clone(),
                    request_id: request_id.clone(),
                    finished_at: Instant::now(),
                },
            );
        }
    }
    if !caller_gone {
        write_ask_outcome(&mut w, outcome).await;
    }
    // A setup check never moves the active channel: it only tried a route out.
    finish_request_bookkeeping(
        state,
        &entry,
        &request_id,
        auto && probe_policy.follow_active_channel
            && entry.coordinator.winner_channel_id().as_deref() != Some("supervisor"),
    )
    .await;
}

async fn dispatch_entry_to_human(
    state: &Arc<ServerState>,
    entry: &Arc<RequestEntry>,
    w: &mut Writer,
    from_mcp: bool,
    agent_resolution: Option<tokio::sync::oneshot::Receiver<Option<AgentKind>>>,
    restore: bool,
    focus: bool,
) {
    let request_id = entry.request_id.as_str();
    let perf_id = entry.show.perf_id.as_str();
    let perf_autodismiss = entry.show.perf_autodismiss;
    let probe_policy = crate::onboarding::probe::policy(entry.probe);
    let lang = Lang::resolve(&entry.show.lang);
    let kind_env = entry.agent_family();
    // 按接收请求时的 Daemon 配置快照决定是否投放 Popup。配置禁用或无显示
    // 环境时必须完全跳过 Helper，让 IM 成为唯一作答渠道。
    let popup_enabled = probe_policy.popup && {
        // A preview or fresh Ask can follow a mode switch before the OS file watcher delivers it.
        let config = if entry.probe == Some(crate::onboarding::probe::ProbeTarget::Popup) {
            refresh_inbox_config_from_disk(state)
        } else {
            refresh_inbox_config_if_disk_changed(state);
            state.config_snapshot()
        };
        development_popup_enabled(
            &config,
            entry.request().message.development.as_deref(),
            has_display(),
        )
    };
    // 方案3（spec §6.1）：尽早 spawn GUI Helper（独立短命进程，带一次性 token），让其 WebView
    // 初始化与下面的「入站监听 + IM 建连」并行——token 在 `registry.create()` 即登记，helper 可
    // 立即连上，不存在「helper 先连、entry 未注册」竞态。冷启动下这把 IM 建连（数百 ms）整段移出
    // 弹窗端到端关键路径。
    // 方案6：优先领用热池中的预热弹窗（秒级上屏）；池空 / 关 / 无显示 / holder 死 → 回退冷 spawn。
    let popup_ok = popup_enabled && dispatch_popup(entry, state, perf_id, perf_autodismiss);
    if focus && popup_ok && !focus_inbox_request(state, request_id) {
        update_popup_focus(state, |focus| focus.claim_and_focus(request_id));
    }
    if popup_enabled && !popup_ok {
        let _ = ipc::write_msg(
            w,
            &ServerMsg::Warn {
                text: format!("{}failed to spawn popup", crate::i18n::err_prefix(lang)),
            },
        )
        .await;
    }
    if !popup_ok {
        // The popup adapter is registered at creation; drop it so the coordinator only races
        // the surfaces that actually exist (and can tell when none is left).
        entry.coordinator.surface_lost(
            "popup",
            if popup_enabled {
                "failed to spawn popup"
            } else {
                "popup disabled or no display available"
            },
        );
    }

    // 以下都已不在弹窗关键路径上（与上面已 spawn 的 helper 并行执行）：
    // 确保入站消费在线（自身按「有工作中 agent」自门控；与开关无关，使 /status 等命令独立可用）。
    let direct_delivery = entry
        .request()
        .message
        .development
        .as_ref()
        .is_none_or(|info| {
            info.relay || info.delivery == crate::development::verification::Delivery::Channels
        });
    // iOS is attached here, not by `attach_im_channels` (it is no IM candidate): to every
    // ordinary request, and to the test question of the iOS card, which is scoped to it
    // (`docs/specs/ios-setup-experience.md` §9.2).
    let wants_ios = probe_policy.im.reaches_ios() && direct_delivery;
    let attach_ios = async || {
        if let Some(channel) = build_im_channel("ios", entry, &state.config_snapshot(), state).await
        {
            let origin = im_conversation_origin(entry, kind_env);
            attach_channel(entry, channel, entry.request(), &origin, &entry.coordinator);
        }
    };
    let waiting_for_gateway = wants_ios && state.ios.current().is_none();
    if wants_ios && !waiting_for_gateway && !entry.coordinator.has_channel("ios") {
        attach_ios().await;
    }
    ensure_inbound_listeners(state).await;
    // 挂接可用的 IM 渠道（钉钉/…）到本请求的协调器，与弹窗并行抢答。哪些面真正活着由协调器
    // 的渠道表跟踪（会话打不开 / 送达失败会自行退出），这里的返回值只用于埋点。
    let im_attached = match entry.request().message.development.as_ref() {
        Some(info) if !info.relay && info.delivery.uses_formal_relay() => {
            if info.delivery.requires_formal_relay()
                || crate::development::relay::has_grant(&info.id)
            {
                let channel: Arc<dyn Channel> =
                    crate::development::relay::RelayChannel::new(popup_ok);
                let origin = im_conversation_origin(entry, None);
                attach_channel(entry, channel, entry.request(), &origin, &entry.coordinator)
            } else {
                false
            }
        }
        Some(info)
            if !info.relay
                && info.delivery == crate::development::verification::Delivery::LocalOnly =>
        {
            false
        }
        // The popup self-test stays on this computer.
        _ if probe_policy.im == crate::onboarding::probe::ImScope::Nothing => false,
        _ => {
            attach_im_channels(
                entry,
                state,
                w,
                lang,
                popup_enabled,
                kind_env,
                from_mcp,
                agent_resolution,
                probe_policy.im.only(),
            )
            .await
        }
    };
    crate::perf::mark(perf_id, "dmn.im_done");
    // Only a request with no other surface needs to wait for startup. The slot is installed
    // as soon as construction finishes, independently of the broker's network connection.
    if !popup_ok && !im_attached && waiting_for_gateway {
        match tokio::time::timeout(Duration::from_secs(2), state.ios.settled()).await {
            Ok(Some(_)) => attach_ios().await,
            Ok(None) => {}
            Err(_) => log("timed out waiting for mobile gateway construction"),
        }
    }
    if !popup_ok && !im_attached && !entry.coordinator.has_channel("ios") {
        log(&format!(
            "request {} has no popup and no IM surface; failing with exit {}",
            request_id,
            crate::app::EXIT_NO_CHANNEL
        ));
    }
    // An incoming question temporarily suppresses watch updates. Save the
    // current position so watching can resume as soon as the answer arrives.
    for ch in ["feishu", "telegram", "slack"] {
        if entry.coordinator.has_channel(ch) {
            mark_watch_disturbed(state, ch);
        }
    }
    // A persistent IM connection may just have come online. Refresh its status.
    broadcast_tray_state(state);

    // Every surface this request will ever get is attached now. From here on the coordinator
    // fails the request (exit 3 + stderr) as soon as the last surface is gone — including the
    // static "no popup and no IM" case, which arrives through `final_rx` like any other outcome —
    // instead of letting the CLI wait for an answer nobody can give.
    if restore {
        if let Err(error) = entry.coordinator.restore_answer() {
            log(&format!("cannot resume accepted answer: {error}"));
        }
    }
    entry.coordinator.mark_surfaces_settled();

    // A popup connection timeout fails only that surface. Other channels can still answer.
    if popup_ok {
        spawn_gui_watchdog(entry.clone(), state.clone());
    }
}

fn interrupted_ask(reason: &str) -> RenderOutcome {
    RenderOutcome {
        stdout: String::new(),
        stderr: Some(format!(
            "AskHuman: {reason}. The question may already have been delivered. Check show_last (--show-last) before retrying."
        )),
        exit_code: 3,
    }
}

async fn write_ask_outcome(w: &mut Writer, outcome: RenderOutcome) -> bool {
    if let Some(text) = outcome.stderr {
        let _ = ipc::write_msg(w, &ServerMsg::Warn { text }).await;
    }
    ipc::write_msg(
        w,
        &ServerMsg::Final {
            stdout: outcome.stdout,
            exit_code: outcome.exit_code,
        },
    )
    .await
    .is_ok()
}

/// 一次提问完结后的公共收尾：活跃槽、弹窗焦点、登记表、菜单栏与 `/watch` 跟底。
/// 原始调用方是否还连着都要走这一段（合流场景下它可能早就断开了）。
async fn finish_request_bookkeeping(
    state: &Arc<ServerState>,
    entry: &Arc<request::RequestEntry>,
    request_id: &str,
    auto: bool,
) {
    // 「在哪个渠道作答就用哪个」：把活跃槽更新为本次作答渠道（弹窗作答 → "popup"，即不再发 IM）。
    // 若由此从某 IM 切走，旧 IM 在 set_active_channel 内收反激活提示。仅自动激活开时生效。
    if auto
        && !entry
            .request()
            .message
            .development
            .as_ref()
            .is_some_and(|info| info.relay)
    {
        if let Some(winner) = entry.coordinator.winner_channel_id() {
            if entry.coordinator.mac_winner.load(Ordering::SeqCst) {
                inbound::activate_slot(state, "popup", false).await;
            } else {
                set_active_channel(state, &winner).await;
            }
        }
    }
    if let Some(gateway) = ios_gateway(state) {
        let lang = crate::i18n::Lang::resolve(&entry.show.lang);
        let resolution = match entry.coordinator.winner_channel_id() {
            Some(winner) if entry.coordinator.answered() => {
                crate::ios::gateway::requests::Resolution::AnsweredElsewhere(
                    crate::app::coordinator::display_name(&winner, lang),
                )
            }
            Some(winner) => crate::ios::gateway::requests::Resolution::Cancelled(
                crate::app::coordinator::display_name(&winner, lang),
            ),
            None => crate::ios::gateway::requests::Resolution::Cancelled(String::new()),
        };
        gateway.record_mac_outcome(request_id, resolution);
    }
    update_popup_focus(state, |focus| focus.terminal(request_id));
    entry.cancel.notify_waiters();
    state.registry.remove(request_id);
    collab::record_ask(
        state,
        entry,
        if entry.coordinator.answered() {
            crate::agents::collab::ActivityStatus::Ok
        } else {
            crate::agents::collab::ActivityStatus::Error
        },
    );
    // 在途请求数 -1：刷新菜单栏状态。
    broadcast_tray_state(state);
    // /watch：答复完结 → 「正在等待你的回答」状态解除，即时进卡。对参与了本次问答的渠道，
    // 清零该渠道订阅的跟底节流：**已被提问卡淹没**的卡在下一次内容变化时立即跟底重发
    // （用户定案：答完能马上在底部看到自己的回答产生的更新）。**不**标记扰动——作答本身
    // 只是就地编辑提问卡、不产生新消息；提问期间新发的 watch 卡仍在底部，重发只会造出
    // 连续两张卡（验收反馈修正）。淹没判定完全依据提问卡发出时刻（attach 处已标记）。
    for ch in ["feishu", "telegram", "slack"] {
        if entry.coordinator.has_channel(ch) {
            for s in state
                .watch
                .subs
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|s| s.channel == ch)
            {
                s.last_move_ms = 0;
            }
        }
    }
    state.watch.notify.notify_one();
    log(&format!("request {} done", request_id));
}

/// 合流上来的调用方（spec duplicate-ask-coalescing D3）：同会话的同一个提问已经挂在人面前，
/// 这里只等那张卡的结果，不再弹窗、不投 IM、不碰托盘 / watch / 用户 hook——它们都属于
/// 「那一次提问」，已经发生过了。本连接断开也只是少一个等待者，绝不取消别人还在等的卡片。
async fn handle_coalesced(
    entry: Arc<request::RequestEntry>,
    mut follower_rx: tokio::sync::mpsc::UnboundedReceiver<crate::app::RenderOutcome>,
    mut reader: Reader,
    mut w: Writer,
    mut legacy: Option<live_update::LegacyWaiter>,
) {
    let request_id = entry.request_id.clone();
    log(&format!(
        "request {} coalesced (waiters={})",
        request_id,
        entry.waiter_count()
    ));
    if ipc::write_msg(
        &mut w,
        &ServerMsg::Accepted {
            request_id: request_id.clone(),
        },
    )
    .await
    .is_err()
    {
        entry.release_waiter();
        return;
    }

    let outcome = tokio::select! {
        o = follower_rx.recv() => o,
        _ = wait_cli_eof(&mut reader) => {
            entry.release_waiter();
            log(&format!("request {} coalesced caller disconnected", request_id));
            return;
        }
    };

    let outcome = match (&legacy, outcome) {
        (Some(waiter), Some(answer)) => waiter.answer(answer),
        (_, outcome) => outcome,
    };
    let received = outcome.is_some();
    let outcome = outcome.unwrap_or_else(|| {
        interrupted_ask("The shared request ended before this coalesced caller received the reply")
    });
    let written = write_ask_outcome(&mut w, outcome).await;
    if let Some(waiter) = &mut legacy {
        waiter.delivered = received && written;
    }
    entry.release_waiter();
}

/// GUI Helper 连接：凭 token 关联请求，随后进入 `serve_gui`（下发 show、收 answer 投递协调器）。
async fn handle_gui(token: String, reader: Reader, w: Writer, state: &Arc<ServerState>) {
    let Some(entry) = state.registry.attach_gui(&token) else {
        log("gui hello with unknown token; closing");
        return;
    };
    // GUI 发送端：专用写任务串行写出 ServerMsg，供 show 下发与 adapter cancel 共用。
    let (gui_tx, mut gui_rx) = tokio::sync::mpsc::unbounded_channel::<ServerMsg>();
    let mut w = w;
    let announcement = state.popup_announcement.clone();
    let writer = tokio::spawn(async move {
        while let Some(msg) = gui_rx.recv().await {
            if inbox::write_popup_message(&mut w, &msg, &announcement)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    match entry {
        InteractionEntry::Remote(_) => unreachable!("only owned requests have helper tokens"),
        InteractionEntry::Ask(entry) => serve_gui(entry, reader, gui_tx, writer, state).await,
        InteractionEntry::Confirm(entry) => {
            serve_confirm_gui(entry, reader, gui_tx, writer, state).await
        }
    }
}

/// Merge popup identity pushed by the process walk with the registered session's identity.
fn popup_resolved_agent(state: &ServerState, entry: &RequestEntry) -> request::ResolvedAgent {
    let pushed = entry
        .resolved_agent
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_default();
    let registered = entry
        .agent_session_id
        .as_deref()
        .and_then(|session_id| state.agents.focus_identity(session_id));
    request::ResolvedAgent {
        kind: pushed.kind.or_else(|| {
            registered
                .as_ref()
                .map(|(kind, _, _)| kind.as_str().to_string())
        }),
        pid: pushed
            .pid
            .or_else(|| registered.as_ref().and_then(|(_, pid, _)| *pid)),
        launch_id: pushed.launch_id.or_else(|| {
            registered
                .as_ref()
                .and_then(|(_, _, launch_id)| launch_id.clone())
        }),
    }
}

/// 冷/热弹窗共用的「服务」尾段：登记 `entry.gui` 写端、下发 show、补发 AgentResolved/UpdateState，
/// 随后读 GUI 答复 / 等取消通知，收尾清空 `entry.gui` 槽并结束写任务（→ Helper EOF 退出）。
/// 冷路径由 `handle_gui` 在 token 握手后调用；热路径由 `handle_gui_warm` 在被领用后调用。
async fn serve_gui(
    entry: Arc<request::RequestEntry>,
    reader: Reader,
    gui_tx: tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    writer: tokio::task::JoinHandle<()>,
    state: &Arc<ServerState>,
) {
    entry.gui_connected.store(true, Ordering::SeqCst);
    if let Ok(mut slot) = entry.gui.lock() {
        *slot = Some(gui_tx.clone());
    }

    if entry.coordinator.is_finalizing() {
        // The request already ended (answered elsewhere, cancelled, or every surface was lost
        // and it failed). Do not show a question nobody is waiting for; close the helper.
        let _ = gui_tx.send(ServerMsg::Cancel {
            request_id: entry.request_id.clone(),
            winner: "system".to_string(),
            keep_draft: false,
        });
        inbox::detach_entry(&InteractionEntry::Ask(entry.clone()), &gui_tx);
        drop(gui_tx);
        let _ = writer.await;
        return;
    }
    if !entry.coordinator.has_channel("popup") {
        // The watchdog gave the popup up while IM surfaces kept the request alive; a helper that
        // shows up late is still a perfectly good place to answer, so let it rejoin the race.
        entry
            .coordinator
            .register(Arc::new(GuiHelperPopupChannel::new(
                entry.request_id.clone(),
                entry.gui.clone(),
            )));
    }

    // 下发题目。
    inbox::show_entry(&InteractionEntry::Ask(entry.clone()), &gui_tx, state);

    // 方案5(b)：若调用方 agent 已异步解析完成（walk 早于本连接），握手即补发 AgentResolved
    // （覆盖「解析早于 helper 连接」竞态；解析晚于连接的情形由 spawn_agent_resolve 自行推送）。
    if entry.request().r#async {
        inbox::refresh_note_mode(state, &entry, &gui_tx);
    } else {
        let resolved = popup_resolved_agent(state, &entry);
        if resolved.kind.is_some() || resolved.pid.is_some() || resolved.launch_id.is_some() {
            let _ = gui_tx.send(ServerMsg::AgentResolved {
                request_id: Some(entry.request_id.clone()),
                kind: resolved.kind,
                pid: resolved.pid,
                launch_id: resolved.launch_id,
                reply_mode: None,
            });
        }
    }

    // 握手即带上当前自更新态（有更新 / 待生效），使弹窗一打开就知道，无需等下次广播。
    {
        let u = state.update.lock().unwrap();
        let _ = gui_tx.send(ServerMsg::UpdateState {
            available: u.available,
            latest_version: u.latest_version.clone(),
            pending: u.pending,
        });
    }

    // Keep the socket alive after a terminal decision until the native window confirms dismissal.
    // This prevents the next popup from taking focus while the previous window is still closing.
    let dismiss_timeout = tokio::time::sleep(Duration::from_secs(24 * 60 * 60));
    tokio::pin!(dismiss_timeout);
    let mut reader = ipc::MessageReader::new(reader);
    let mut awaiting_dismissal = false;
    let mut answer_received = false;
    let mut dismissal_received = false;
    let mut failed = false;
    loop {
        tokio::select! {
            msg = reader.read::<ClientMsg>() => {
                let reason = match &msg {
                    Ok(None) => Some("eof".to_owned()),
                    Err(error) => Some(ipc::error_summary(error)),
                    _ => None,
                };
                if let Some(reason) = reason {
                    log(&format!("popup disconnected request_id={} reason={reason}", entry.request_id));
                }
                match msg {
                    Ok(Some(ClientMsg::PopupReady {
                        request_id,
                        window_number,
                    })) if request_id == entry.request_id => {
                        entry.gui_ready.store(true, Ordering::SeqCst);
                        update_popup_focus(state, |focus| {
                            focus.ready(&request_id, ReadyMetadata { window_number })
                        });
                    }
                    Ok(Some(ClientMsg::PopupFocused { request_id }))
                        if request_id == entry.request_id =>
                    {
                        update_popup_focus(state, |focus| focus.claim(&request_id));
                        inbox::refresh_note_mode(state, &entry, &gui_tx);
                    }
                    Ok(Some(ClientMsg::PopupDismissed { request_id }))
                        if request_id == entry.request_id =>
                    {
                        update_popup_focus(state, |focus| focus.dismissed(&request_id));
                        if !answer_received {
                            entry.coordinator.submit(ChannelResult::cancel("popup"));
                        }
                        dismissal_received = true;
                        break;
                    }
                    Ok(Some(ClientMsg::Answer {
                        action,
                        answers,
                        directive,
                        annotations,
                        attachment_annotations,
                        wake,
                        ..
                    })) => {
                        if answer_received {
                            continue;
                        }
                        let result = match action {
                            ChannelAction::Send => ChannelResult {
                                action: ChannelAction::Send,
                                answers,
                                source_channel_id: "popup".to_string(),
                                annotations,
                                attachment_annotations,
                                interjections: Vec::new(),
                            },
                            ChannelAction::Cancel => ChannelResult::cancel("popup"),
                        };
                        let won = match inbox::submit_ask_answer(state, &entry, result, directive, wake).await {
                            Ok(won) => won,
                            Err(error) => {
                                if let Err(error) = gui_tx.send(ServerMsg::PopupSubmissionAck {
                                    request_id: entry.request_id.clone(),
                                    winner: None,
                                    error: Some(error),
                                }) {
                                    log(&format!("cannot return note rejection: {error}"));
                                }
                                continue;
                            }
                        };
                        if entry.request().recovery.is_some() {
                            if !won && entry.coordinator.winner_channel_id().is_none() { continue; }
                            let _ = gui_tx.send(ServerMsg::PopupSubmissionAck { request_id: entry.request_id.clone(), winner: entry.coordinator.winner_channel_id(), error: None });
                        }
                        answer_received = true;
                        awaiting_dismissal = true;
                        dismiss_timeout.as_mut().reset(
                            tokio::time::Instant::now() + Duration::from_millis(750),
                        );
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        failed = !answer_received && !entry.coordinator.is_finalizing();
                        break;
                    }
                }
            }
            _ = entry.cancel.notified(), if !awaiting_dismissal => {
                awaiting_dismissal = true;
                dismiss_timeout.as_mut().reset(
                    tokio::time::Instant::now() + Duration::from_millis(750),
                );
            }
            _ = &mut dismiss_timeout, if awaiting_dismissal => break,
        }
    }

    let detached = inbox::detach_entry(&InteractionEntry::Ask(entry.clone()), &gui_tx);
    if detached && failed {
        entry.coordinator.surface_lost(
            "popup",
            "popup closed unexpectedly before an answer was given",
        );
    }
    drop(gui_tx);
    let _ = writer.await;
    if detached && !dismissal_received {
        update_popup_focus(state, |focus| focus.disconnected(&entry.request_id));
    }
}

/// Structured confirmation popup service. A helper disconnect is a channel failure, never a
/// synthetic denial. Readiness is accepted only after the frontend reports its first paint.
async fn serve_confirm_gui(
    entry: Arc<request::ConfirmEntry>,
    reader: Reader,
    gui_tx: tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    writer: tokio::task::JoinHandle<()>,
    state: &Arc<ServerState>,
) {
    entry.gui_connected.store(true, Ordering::SeqCst);
    if let Ok(mut slot) = entry.gui.lock() {
        *slot = Some(gui_tx.clone());
    }
    inbox::show_entry(&InteractionEntry::Confirm(entry.clone()), &gui_tx, state);

    {
        let update = state.update.lock().unwrap();
        let _ = gui_tx.send(ServerMsg::UpdateState {
            available: update.available,
            latest_version: update.latest_version.clone(),
            pending: update.pending,
        });
    }

    let mut reader = ipc::MessageReader::new(reader);
    let mut failed = false;
    let dismiss_timeout = tokio::time::sleep(Duration::from_secs(24 * 60 * 60));
    tokio::pin!(dismiss_timeout);
    let mut awaiting_dismissal = false;
    let mut answer_received = false;
    let mut dismissal_received = false;
    loop {
        tokio::select! {
            msg = reader.read::<ClientMsg>() => {
                let reason = match &msg {
                    Ok(None) => Some("eof".to_owned()),
                    Err(error) => Some(ipc::error_summary(error)),
                    _ => None,
                };
                if let Some(reason) = reason {
                    log(&format!("confirmation popup disconnected request_id={} reason={reason}", entry.request_id));
                }
                match msg {
                    Ok(Some(ClientMsg::PopupReady {
                        request_id,
                        window_number,
                    })) if request_id == entry.request_id => {
                        update_popup_focus(state, |focus| {
                            focus.ready(&request_id, ReadyMetadata { window_number })
                        });
                    }
                    Ok(Some(ClientMsg::PopupFocused { request_id }))
                        if request_id == entry.request_id =>
                    {
                        update_popup_focus(state, |focus| focus.claim(&request_id));
                    }
                    Ok(Some(ClientMsg::PopupDismissed { request_id }))
                        if request_id == entry.request_id =>
                    {
                        update_popup_focus(state, |focus| focus.dismissed(&request_id));
                        failed = !answer_received && !awaiting_dismissal;
                        dismissal_received = true;
                        break;
                    }
                    Ok(Some(ClientMsg::ConfirmReady { request_id }))
                        if request_id == entry.request_id =>
                    {
                        if !entry.is_ready("popup") && !entry.mark_ready("popup", String::new()) {
                            failed = true;
                            break;
                        }
                    }
                    Ok(Some(ClientMsg::ConfirmAnswer {
                        request_id,
                        choice_index,
                        comment,
                    })) if request_id == entry.request_id => {
                        if entry.coordinator.recovery().is_some_and(|context| context.is_suspended()) { continue; }
                        if !entry.is_ready("popup") {
                            log(&format!(
                                "confirmation answer arrived before popup ready for {}",
                                entry.request_id
                            ));
                            continue;
                        }
                        match entry.coordinator.submit_wire(
                            choice_index,
                            comment,
                            "popup",
                        ) {
                            Ok(won) => {
                                if entry.coordinator.recovery().is_some() {
                                    if !won && entry.coordinator.winner_channel_id().is_none() { continue; }
                                    let _ = gui_tx.send(ServerMsg::PopupSubmissionAck { request_id: entry.request_id.clone(), winner: entry.coordinator.winner_channel_id(), error: None });
                                }
                                answer_received = true;
                                awaiting_dismissal = true;
                                dismiss_timeout.as_mut().reset(
                                    tokio::time::Instant::now() + Duration::from_millis(750),
                                );
                            }
                            Err(error) => {
                                log(&format!("invalid popup confirmation answer for {}: {error}", entry.request_id));
                                if entry.coordinator.recovery().is_some() && !error.starts_with("unable to save") && !error.starts_with("updating") {
                                    let _ = gui_tx.send(ServerMsg::PopupSubmissionAck { request_id: entry.request_id.clone(), winner: None, error: Some(error) });
                                }
                            }
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        failed = !answer_received && !awaiting_dismissal;
                        break;
                    }
                }
            }
            _ = entry.pause.notified() => break,
            _ = entry.cancel.notified(), if !awaiting_dismissal => {
                awaiting_dismissal = true;
                dismiss_timeout.as_mut().reset(
                    tokio::time::Instant::now() + Duration::from_millis(750),
                );
            }
            _ = &mut dismiss_timeout, if awaiting_dismissal => break,
        }
    }

    let detached = inbox::detach_entry(&InteractionEntry::Confirm(entry.clone()), &gui_tx);
    if detached && failed && entry.mark_failed("popup", "popup helper disconnected") {
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
    }
    drop(gui_tx);
    let _ = writer.await;
    if detached && !dismissal_received {
        update_popup_focus(state, |focus| focus.disconnected(&entry.request_id));
    }
}

/// Legacy independent warm-popup handshake (`ClientMsg::GuiWarmReady` / `ClientOperation::WarmPopup`).
/// Independent popup mode is retired in Phase 1 soft sunset, so any standby warm helper from a
/// previous binary is closed immediately and exits on EOF instead of sitting idle in memory.
async fn handle_gui_warm(reader: Reader, writer: Writer, state: &Arc<ServerState>) {
    handle_gui_warm_supported(reader, writer, state, None).await;
}

async fn handle_gui_warm_supported(
    reader: Reader,
    writer: Writer,
    _state: &Arc<ServerState>,
    _recovery_pid: Option<u32>,
) {
    drop(reader);
    drop(writer);
    log("closed legacy independent warm popup helper");
}

/// 按配置兜底拉起 GUI 宿主（spec D14）：`menu_bar_icon != off` 且托盘可用时尝试 spawn。
/// 单实例由宿主自身 flock 去重；always 主要靠登录项，此处为兜底。失败静默。
fn maybe_spawn_gui_host(config: &AppConfig) {
    use crate::config::MenuBarIconMode;
    if config.general.menu_bar_icon == MenuBarIconMode::Off {
        return;
    }
    if !has_display() {
        return;
    }
    if let Err(e) = crate::gui_host::spawn_detached() {
        log(&format!("failed to spawn gui-host: {}", e));
    }
}

/// 等待 CLI 提交连接断开（提交后 CLI 不再发消息；任何 EOF/错误即视为断开）。
async fn wait_cli_eof(reader: &mut Reader) {
    loop {
        match ipc::read_msg::<_, ClientMsg>(reader).await {
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return,
        }
    }
}

/// 看门狗：限定时间内 GUI 未连上 → 弹窗面视为丢失。协调器据此决定：还有 IM 渠道就继续等答，
/// 一个都没有则以退出码 3 + stderr 收尾（不再伪装成用户取消）。
fn spawn_gui_watchdog(entry: Arc<RequestEntry>, state: Arc<ServerState>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(request::GUI_CONNECT_TIMEOUT_SECS)).await;
        if !entry.gui_ready.load(Ordering::SeqCst) {
            update_popup_focus(&state, |focus| focus.dispatch_failed(&entry.request_id));
            log(&format!(
                "request {} popup did not become ready; dropping the popup surface",
                entry.request_id
            ));
            // If this was the last surface the coordinator fails the request and the request
            // handler's bookkeeping closes any half-connected helper. If IM surfaces remain, a
            // helper that still shows up later rejoins the race in `serve_gui`.
            entry
                .coordinator
                .surface_lost("popup", "GUI popup failed to start");
        }
    });
}

fn spawn_confirm_popup_watchdog(entry: Arc<request::ConfirmEntry>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(request::GUI_CONNECT_TIMEOUT_SECS)).await;
        if entry.mark_starting_failed("popup", "popup did not become ready in time") {
            entry
                .coordinator
                .fallback(ConfirmFallbackReason::NoAvailableChannel);
            entry.cancel.notify_waiters();
        }
    });
}

/// Whether a live-update handoff has begun. No router may be started or kept from then on: the
/// successor daemon owns the channels (Telegram's single poll offset above all).
fn handoff_suspending(state: &ServerState) -> bool {
    state
        .recovery
        .as_ref()
        .is_some_and(|runtime| runtime.suspending.load(Ordering::SeqCst))
}

// The four `ensure_*_router` functions share one shape (see `conn_slot` for why):
//   1. A live router is returned without waiting, even while another request is still connecting.
//   2. Otherwise queue for the right to connect, re-check what the previous holder left, connect.
//   3. Install the new router unless a handoff began or the slot was invalidated since this call
//      arrived; a router that connected during a handoff is paused (before the gate is released)
//      and the request gets no router.

/// 取得（必要时惰性建连）钉钉 Router；连接已死则重连。失败返回 None。
async fn ensure_dd_router(
    state: &Arc<ServerState>,
    client_id: &str,
    client_secret: &str,
) -> Option<Arc<DdRouter>> {
    if handoff_suspending(state) {
        return None;
    }
    if let Some(r) = state.dd_router.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    let attempt = state.dd_router.begin_connect().await;
    if let Some(r) = attempt.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    if handoff_suspending(state) {
        return None;
    }
    match DdRouter::connect(client_id, client_secret).await {
        Ok(r) => {
            log("dingtalk router connected");
            crate::channels::health::clear("dingding");
            match attempt.install(&r, || handoff_suspending(state)) {
                Installed::Shared { .. } | Installed::Private => Some(r),
                Installed::Suspended => {
                    // The attempt still holds the gate here, so live-update preparation (which
                    // reads the slot through `settled`) waits for this pause to finish.
                    r.pause().await;
                    None
                }
            }
        }
        Err(e) => {
            log(&format!("dingtalk router connect failed: {}", e));
            crate::channels::health::report("dingding", e);
            attempt.failed();
            None
        }
    }
}

/// 取得（必要时惰性建连）飞书 Router；连接已死则重连。失败返回 None。
async fn ensure_fs_router(
    state: &Arc<ServerState>,
    cfg: &crate::config::FeishuChannelConfig,
) -> Option<Arc<FsRouter>> {
    if handoff_suspending(state) {
        return None;
    }
    if let Some(r) = state.fs_router.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    let attempt = state.fs_router.begin_connect().await;
    if let Some(r) = attempt.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    if handoff_suspending(state) {
        return None;
    }
    match FsRouter::connect(cfg).await {
        Ok(r) => {
            log("feishu router connected");
            crate::channels::health::clear("feishu");
            match attempt.install(&r, || handoff_suspending(state)) {
                Installed::Shared { .. } | Installed::Private => Some(r),
                Installed::Suspended => {
                    // The attempt still holds the gate here, so live-update preparation (which
                    // reads the slot through `settled`) waits for this pause to finish.
                    r.pause().await;
                    None
                }
            }
        }
        Err(e) => {
            log(&format!("feishu router connect failed: {}", e));
            crate::channels::health::report("feishu", e);
            attempt.failed();
            None
        }
    }
}

/// 取得（必要时惰性建连）Telegram Router；轮询器已停则重建。失败返回 None。
async fn ensure_tg_router(
    state: &Arc<ServerState>,
    cfg: &crate::config::TelegramChannelConfig,
) -> Option<Arc<TgRouter>> {
    if handoff_suspending(state) {
        return None;
    }
    if let Some(r) = state.tg_router.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    let attempt = state.tg_router.begin_connect().await;
    if let Some(r) = attempt.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    if handoff_suspending(state) {
        return None;
    }
    let connected = match &state.recovery {
        Some(runtime) => {
            let weak = Arc::downgrade(runtime);
            TgRouter::connect_recoverable(
                cfg,
                runtime.store.clone(),
                Arc::new(move || {
                    weak.upgrade()
                        .is_some_and(|runtime| !runtime.is_restoring())
                }),
            )
            .await
        }
        None => TgRouter::connect(cfg).await,
    };
    match connected {
        Ok(r) => {
            log("telegram router connected");
            match attempt.install(&r, || handoff_suspending(state)) {
                Installed::Shared { .. } | Installed::Private => Some(r),
                Installed::Suspended => {
                    // The attempt still holds the gate here, so live-update preparation (which
                    // reads the slot through `settled`) waits for this pause to finish.
                    r.pause().await;
                    None
                }
            }
        }
        Err(e) => {
            log(&format!("telegram router connect failed: {}", e));
            crate::channels::health::report("telegram", e);
            attempt.failed();
            None
        }
    }
}

/// 取得（必要时惰性建连）Slack Router；连接已死则重连。失败返回 None。
async fn ensure_sl_router(
    state: &Arc<ServerState>,
    cfg: &crate::config::SlackChannelConfig,
) -> Option<Arc<SlRouter>> {
    if handoff_suspending(state) {
        return None;
    }
    if let Some(r) = state.sl_router.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    let attempt = state.sl_router.begin_connect().await;
    if let Some(r) = attempt.current().filter(|r| r.is_alive()) {
        return Some(r);
    }
    if handoff_suspending(state) {
        return None;
    }
    match SlRouter::connect(cfg).await {
        Ok(r) => {
            log("slack router connected");
            crate::channels::health::clear("slack");
            match attempt.install(&r, || handoff_suspending(state)) {
                Installed::Shared { .. } | Installed::Private => Some(r),
                Installed::Suspended => {
                    // The attempt still holds the gate here, so live-update preparation (which
                    // reads the slot through `settled`) waits for this pause to finish.
                    r.pause().await;
                    None
                }
            }
        }
        Err(e) => {
            log(&format!("slack router connect failed: {}", e));
            crate::channels::health::report("slack", e);
            attempt.failed();
            None
        }
    }
}

/// 按当前配置把可用 IM 渠道挂到请求协调器上（与弹窗并行抢答）。返回是否至少挂上一个。
/// 失败的渠道经 `Warn` 流给 CLI stderr，并记 daemon.log。
/// 方案5(b)：accept 后**异步**从 `caller_pid` 向上 walk 进程树解析调用方 agent（家族 + pid），完成后
/// 补刷注册表活动（补 pid / env 判不出家族的 MCP 兜底）并把结果存入 `entry` + 经 `AgentResolved`
/// 后推弹窗 badge。`kind_env` 为 CLI 经 env 已判出的家族（None=未判出，典型 MCP `env_clear` → `walk_any`
/// 兜底）。`ps` 游走是阻塞调用，放 blocking 线程；`caller_pid==0`（旧 CLI 不带）则跳过。
/// 整段不阻塞请求关键路径（弹窗已先 spawn）。
#[allow(clippy::too_many_arguments)] // args mirror the submit-time hints; grouping adds churn without clarity
fn spawn_agent_resolve(
    entry: Arc<RequestEntry>,
    state: Arc<ServerState>,
    caller_pid: u32,
    kind_env: Option<AgentKind>,
    sid_env: Option<String>,
    from_mcp: bool,
    register_working: bool,
    cwd: Option<String>,
) -> Option<tokio::sync::oneshot::Receiver<Option<AgentKind>>> {
    if caller_pid == 0 {
        return None;
    }
    let (resolved_tx, resolved_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let resolved = tokio::task::spawn_blocking(move || match kind_env {
            Some(kind) => {
                crate::agents::detect::walk_agent_pid(kind, caller_pid).map(|pid| (kind, pid))
            }
            // env 判不出家族（典型 MCP，env_clear）：进程树兜底找任意家族 agent 祖先。
            None if from_mcp => crate::agents::detect::walk_any_agent(caller_pid),
            None => None,
        })
        .await
        .ok()
        .flatten();

        // Unblock IM title construction before the remaining registry/history/Popup side effects.
        let _ = resolved_tx.send(resolved.as_ref().map(|(kind, _)| *kind));

        let Some((kind, pid)) = resolved else {
            return;
        };

        // 注册表活动：env 有会话 → 按 session 刷新并补 pid；否则（MCP）按 pid 刷新（只更新、绝不新建）。
        let changed = match (kind_env, &sid_env) {
            _ if entry.held => false,
            (Some(k), Some(sid)) => record_ask_activity(
                &state,
                k,
                sid,
                Some(pid),
                cwd,
                register_working,
                AskReport::ProcessResolved,
            ),
            _ => state.agents.touch_activity_by_pid(kind, pid),
        };
        if changed {
            state.agents.persist();
        }

        // 回填协调器的 agent 家族（MCP 场景 env 判不出，历史记录只有这条路能拿到）。
        entry.coordinator.set_agent_kind(kind.as_str().to_string());

        // 存入 entry + 后推弹窗（helper 已连上则即送；未连则握手时由 handle_gui 补发，覆盖竞态）。
        let launch_id = sid_env.as_deref().and_then(|session_id| {
            state
                .agents
                .focus_identity(session_id)
                .and_then(|(_, _, launch_id)| launch_id)
        });
        let resolved = request::ResolvedAgent {
            kind: Some(kind.as_str().to_string()),
            pid: Some(pid),
            launch_id,
        };
        if let Ok(mut slot) = entry.resolved_agent.lock() {
            *slot = Some(resolved.clone());
        }
        // The pending list now names this request's Agent (an MCP caller's family is only known
        // from here); tell the menu-bar subscribers, the setup wizard's Agent check among them.
        if changed {
            broadcast_agents_state(&state);
        } else {
            broadcast_tray_state(&state);
        }
        if let Ok(slot) = entry.gui.lock() {
            if let Some(tx) = slot.as_ref() {
                let _ = tx.send(ServerMsg::AgentResolved {
                    request_id: Some(entry.request_id.clone()),
                    kind: resolved.kind,
                    pid: resolved.pid,
                    launch_id: resolved.launch_id,
                    reply_mode: None,
                });
                // A trusted session can be available before its Agent family is resolved.
                if entry.show.agent_kind.is_none() {
                    inbox::refresh_session_title(&InteractionEntry::Ask(entry.clone()), tx, &state);
                }
            }
        }
    });
    Some(resolved_rx)
}

async fn agent_kind_for_im(
    known: Option<AgentKind>,
    from_mcp: bool,
    resolution: Option<tokio::sync::oneshot::Receiver<Option<AgentKind>>>,
) -> Option<AgentKind> {
    if known.is_some() || !from_mcp {
        return known;
    }
    let receiver = resolution?;
    match tokio::time::timeout(Duration::from_millis(IM_AGENT_RESOLVE_WAIT_MS), receiver).await {
        Ok(Ok(kind)) => kind,
        Ok(Err(_)) | Err(_) => None,
    }
}

fn development_popup_enabled(
    config: &AppConfig,
    info: Option<&crate::development::verification::VerificationInfo>,
    display: bool,
) -> bool {
    use crate::development::verification::Delivery;
    match info {
        Some(info)
            if info.relay || matches!(info.delivery, Delivery::Remote | Delivery::Channels) =>
        {
            false
        }
        Some(info) if info.delivery.opens_dev_popup() => popup_should_dispatch(config, display),
        _ => popup_should_dispatch(config, display),
    }
}

/// 是否启用了任一 IM 渠道（仅看非密钥的 `enabled` 标志）。用于方案4 在读钥匙串前的廉价门控：
/// 可安全用 `load_without_secrets()` 的结果判定（`enabled` 不是密钥）。
fn any_im_enabled(config: &AppConfig) -> bool {
    let ch = &config.channels;
    ch.dingding.enabled
        || ch.feishu.enabled
        || ch.telegram.enabled
        || ch.slack.enabled
        || ch.ios.enabled
}

/// IM channels whose configuration is complete and that can really deliver, in the established
/// delivery order. Does **not** include iOS: it is exempt from the active slot and joins the
/// candidates through [`with_ios`] once the IM candidates are chosen
/// (`docs/specs/ios-alert-timing.md` D1).
fn available_im_channels(config: &AppConfig) -> Vec<&'static str> {
    let mut available = Vec::new();
    if crate::app::is_dingding_active(config) {
        available.push("dingding");
    }
    if crate::app::is_feishu_active(config) {
        available.push("feishu");
    }
    if crate::app::is_telegram_active(config) {
        available.push("telegram");
    }
    if crate::app::is_slack_active(config) {
        available.push("slack");
    }
    available
}

/// iOS takes no part in the active-slot selection of on-demand sending: whenever it can deliver
/// (enabled, with a paired phone) every request is attached to it, whatever the IM candidates
/// are. Whether and when a push goes out is the iOS gateway's call, from the Mac's idle time.
fn with_ios(mut candidates: Vec<&'static str>, ios_deliverable: bool) -> Vec<&'static str> {
    if ios_deliverable && !candidates.contains(&"ios") {
        candidates.push("ios");
    }
    candidates
}

/// 按需发送的统一候选规则：优先活跃槽 ∪ watch；若 Popup 不可用且交集为空，
/// 兜底所有可用 IM，保证不会因失效活跃槽造成零投递。
async fn mac_admitted(state: &ServerState, request_id: &str) -> bool {
    match ios_gateway(state) {
        Some(g) => g.wait_for_mac_admission(request_id).await,
        None => false,
    }
}

fn select_im_delivery_candidates(
    auto_activation: bool,
    available: &[&'static str],
    active: Option<&str>,
    watching: &[String],
    popup_available: bool,
) -> Vec<&'static str> {
    if !auto_activation {
        return available.to_vec();
    }
    let selected: Vec<&'static str> = available
        .iter()
        .copied()
        .filter(|id| active == Some(*id) || watching.iter().any(|watched| watched.as_str() == *id))
        .collect();
    if selected.is_empty() && !popup_available {
        available.to_vec()
    } else {
        selected
    }
}

/// The candidates of a request scoped to one channel (the setup wizard's round-trip check):
/// that channel when it can really deliver, nothing otherwise. The active-channel rules and
/// iOS play no part.
fn scoped_candidates(only: &str, available: &[&'static str]) -> Vec<&'static str> {
    available.iter().copied().filter(|id| *id == only).collect()
}

/// The Agent that asks, as far as it is known: the hint of the caller, else what the daemon
/// resolved from the process tree, else what the caller reported.
fn entry_agent_kind(entry: &RequestEntry, resolved_hint: Option<AgentKind>) -> Option<AgentKind> {
    resolved_hint.or_else(|| entry.agent_family())
}

fn im_conversation_origin(
    entry: &RequestEntry,
    resolved_hint: Option<AgentKind>,
) -> crate::channels::ConversationOrigin {
    let kind = entry_agent_kind(entry, resolved_hint);
    crate::channels::ConversationOrigin::new(
        &entry.show.source,
        kind.map(AgentKind::as_str),
        &entry.show.project,
    )
}

#[allow(clippy::too_many_arguments)] // arguments mirror the request handoff context
async fn attach_im_channels(
    entry: &Arc<RequestEntry>,
    state: &Arc<ServerState>,
    w: &mut Writer,
    lang: Lang,
    popup_available: bool,
    known_agent_kind: Option<AgentKind>,
    from_mcp: bool,
    agent_resolution: Option<tokio::sync::oneshot::Receiver<Option<AgentKind>>>,
    only: Option<&str>,
) -> bool {
    // 方案4（spec §4）的「仅弹窗用户零钥匙串」目标现由缓存快照达成：快照在启动 / 配置变更时
    // 已解析密钥，这里读缓存即可，热路径不再触碰钥匙串与磁盘。
    if entry.supervised_by.lock().unwrap().is_some() {
        return false;
    }
    let config = state.config_snapshot();
    if !any_im_enabled(&config) {
        return false;
    }
    let request = entry.request().clone();
    let sink = entry.coordinator.clone();
    let mut attached = false;

    // 「IM 会话期自动激活」：开关开时，投放渠道 = 当前有效活跃槽 ∪ 正在 watch 本次调用方
    // agent 的渠道。若 Popup 不可用且候选为空，则全发可用 IM 作为可达性兜底。其余情况下，
    // 非候选 IM 由入站监听器保持连接、只监听 here，不发卡片。开关关时维持旧「全发」行为。
    // iOS is exempt from this selection: whenever it can deliver, every request goes to it too
    // (`with_ios`).
    let active = state.active_channel.lock().unwrap().clone();
    let watching: Vec<String> = match entry.agent_session_id.as_ref() {
        Some(sid) => state
            .watch
            .subs
            .lock()
            .unwrap()
            .iter()
            .filter(|s| &s.session_id == sid && !s.rewatchable)
            .map(|s| s.channel.clone())
            .collect(),
        None => Vec::new(),
    };
    let available = available_im_channels(&config);
    let parallel_dev_relay = request
        .message
        .development
        .as_ref()
        .is_some_and(|info| info.is_parallel_relay());
    let relay_without_popup = request
        .message
        .development
        .as_ref()
        .is_some_and(|info| info.relay && !info.local_popup);
    let popup_available = popup_available
        || parallel_dev_relay
        || (only.is_none()
            && config.channels.auto_activation
            && !available.is_empty()
            && select_im_delivery_candidates(true, &available, active.as_deref(), &watching, true)
                .is_empty()
            && mac_admitted(state, &entry.request_id).await);
    let mut candidates = match only {
        // A request scoped to one channel (the setup wizard's round-trip check) goes there and
        // nowhere else: neither the active slot nor iOS adds anything.
        Some(id) => scoped_candidates(id, &available),
        None => with_ios(
            select_im_delivery_candidates(
                config.channels.auto_activation && !relay_without_popup,
                &available,
                active.as_deref(),
                &watching,
                popup_available,
            ),
            ios_can_deliver(state, &config),
        ),
    };
    retain_delivery_routes(
        entry.request().recovery.as_ref(),
        &mut candidates,
        &available,
    );
    if candidates.is_empty() {
        return false;
    }
    // MCP env_clear means the CLI cannot name its Agent. Wait only when this request will actually
    // deliver to IM; Popup has already been dispatched and remains independent of this budget.
    let agent_kind = agent_kind_for_im(known_agent_kind, from_mcp, agent_resolution).await;

    if candidates.contains(&"ios") && !entry.coordinator.has_channel("ios") {
        let session = ios_session_ref(
            state,
            entry_agent_kind(entry, agent_kind),
            entry.agent_session_id.as_deref(),
        );
        match ios_channel_for(state, entry, session) {
            Some(ch) => {
                let origin = im_conversation_origin(entry, agent_kind);
                attached |= attach_channel(entry, ch, &request, &origin, &sink);
            }
            None => {
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::Warn {
                        text: format!(
                            "{}iOS channel is not available",
                            crate::i18n::warn_prefix(lang)
                        ),
                    },
                )
                .await;
            }
        }
    }

    if candidates.contains(&"dingding") && !entry.coordinator.has_channel("dingding") {
        let dd = &config.channels.dingding;
        match ensure_dd_router(state, dd.client_id.trim(), dd.client_secret.trim()).await {
            Some(router) => {
                let ch: Arc<dyn Channel> = Arc::new(DingTalkChannel::shared(dd.clone(), router));
                let origin = im_conversation_origin(entry, agent_kind);
                attached |= attach_channel(entry, ch, &request, &origin, &sink);
            }
            None => {
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::Warn {
                        text: format!(
                            "{}{}",
                            crate::i18n::warn_prefix(lang),
                            crate::i18n::tr(lang, "channel.ddConfigInvalidSkip")
                                .replace("{e}", "Stream connection failed"),
                        ),
                    },
                )
                .await;
            }
        }
    }

    if candidates.contains(&"feishu") && !entry.coordinator.has_channel("feishu") {
        let fs = &config.channels.feishu;
        match ensure_fs_router(state, fs).await {
            Some(router) => {
                let ch: Arc<dyn Channel> = Arc::new(FeishuChannel::shared(fs.clone(), router));
                let origin = im_conversation_origin(entry, agent_kind);
                attached |= attach_channel(entry, ch, &request, &origin, &sink);
            }
            None => {
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::Warn {
                        text: format!(
                            "{}{}",
                            crate::i18n::warn_prefix(lang),
                            crate::i18n::tr(lang, "channel.fsConfigInvalidSkip")
                                .replace("{e}", "WebSocket connection failed"),
                        ),
                    },
                )
                .await;
            }
        }
    }

    if candidates.contains(&"telegram") && !entry.coordinator.has_channel("telegram") {
        let tg = &config.channels.telegram;
        match ensure_tg_router(state, tg).await {
            Some(router) => {
                let ch: Arc<dyn Channel> = Arc::new(TelegramChannel::shared(tg.clone(), router));
                let origin = im_conversation_origin(entry, agent_kind);
                attached |= attach_channel(entry, ch, &request, &origin, &sink);
            }
            None => {
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::Warn {
                        text: format!(
                            "{}{}",
                            crate::i18n::warn_prefix(lang),
                            crate::i18n::tr(lang, "channel.tgConfigInvalidSkip")
                                .replace("{e}", "poller start failed"),
                        ),
                    },
                )
                .await;
            }
        }
    }

    if candidates.contains(&"slack") && !entry.coordinator.has_channel("slack") {
        let sl = &config.channels.slack;
        match ensure_sl_router(state, sl).await {
            Some(router) => {
                let ch: Arc<dyn Channel> = Arc::new(SlackChannel::shared(sl.clone(), router));
                let origin = im_conversation_origin(entry, agent_kind);
                attached |= attach_channel(entry, ch, &request, &origin, &sink);
            }
            None => {
                let _ = ipc::write_msg(
                    w,
                    &ServerMsg::Warn {
                        text: format!(
                            "{}{}",
                            crate::i18n::warn_prefix(lang),
                            crate::i18n::tr(lang, "channel.slConfigInvalidSkip")
                                .replace("{e}", "Socket Mode connection failed"),
                        ),
                    },
                )
                .await;
            }
        }
    }

    attached
}

/// Register + start one IM surface unless the request already reached a terminal state: a popup
/// answer can land while routers are still connecting, and starting a card after that would leave
/// an orphan nobody ever finalizes.
fn attach_channel(
    entry: &Arc<request::RequestEntry>,
    ch: Arc<dyn Channel>,
    request: &crate::models::AskRequest,
    origin: &crate::channels::ConversationOrigin,
    sink: &crate::channels::ResultSink,
) -> bool {
    if entry.coordinator.is_finalizing()
        || entry
            .request()
            .recovery
            .as_ref()
            .is_some_and(|context| context.is_suspended())
    {
        return false;
    }
    if !entry.coordinator.register(ch.clone()) {
        return false;
    }
    ch.start(request, origin, sink.clone());
    true
}

fn retain_delivery_routes(
    context: Option<&Arc<super::recovery::RequestContext>>,
    candidates: &mut Vec<&'static str>,
    available: &[&'static str],
) {
    let Some(context) = context else {
        return;
    };
    match context.channels() {
        Ok(saved) => {
            for id in available {
                if saved.iter().any(|saved| saved == id) && !candidates.contains(id) {
                    candidates.push(*id);
                }
            }
        }
        Err(error) => log(&format!("cannot restore delivery routes: {error}")),
    }
}

fn confirm_im_candidates(
    entry: &Arc<request::ConfirmEntry>,
    state: &Arc<ServerState>,
    config: &AppConfig,
    popup_available: bool,
) -> Vec<&'static str> {
    if entry.pairing.is_some() {
        return ios_gateway(state)
            .filter(|g| g.has_active_phone())
            .map_or_else(Vec::new, |_| vec!["ios"]);
    }
    let active = state.active_channel.lock().unwrap().clone();
    let watching: Vec<String> = state
        .watch
        .subs
        .lock()
        .unwrap()
        .iter()
        .filter(|watch| watch.session_id == entry.agent_session_id && !watch.rewatchable)
        .map(|watch| watch.channel.clone())
        .collect();
    let available = available_im_channels(config);
    let parallel_dev_relay = entry
        .development
        .as_ref()
        .is_some_and(|info| info.is_parallel_relay());
    let relay_without_popup = entry
        .development
        .as_ref()
        .is_some_and(|info| info.relay && !info.local_popup);
    let mut candidates = with_ios(
        select_im_delivery_candidates(
            config.channels.auto_activation && !relay_without_popup,
            &available,
            active.as_deref(),
            &watching,
            popup_available || parallel_dev_relay,
        ),
        ios_can_deliver(state, config),
    );
    retain_delivery_routes(
        entry.coordinator.recovery().as_ref(),
        &mut candidates,
        &available,
    );
    candidates
}

async fn attach_confirm_im_channels(
    entry: &Arc<request::ConfirmEntry>,
    state: &Arc<ServerState>,
    config: &AppConfig,
    candidates: &[&str],
) {
    for channel in candidates
        .iter()
        .filter(|channel| **channel == "ios")
        .chain(candidates.iter().filter(|channel| **channel != "ios"))
    {
        entry.start_delivery(*channel);
        match *channel {
            "feishu" => match ensure_fs_router(state, &config.channels.feishu).await {
                Some(router) => crate::channels::confirm::start_feishu(
                    entry.clone(),
                    config.channels.feishu.clone(),
                    router,
                ),
                None => {
                    if entry.mark_failed("feishu", "Feishu router unavailable") {
                        entry
                            .coordinator
                            .fallback(ConfirmFallbackReason::NoAvailableChannel);
                    }
                }
            },
            "telegram" => match ensure_tg_router(state, &config.channels.telegram).await {
                Some(router) => crate::channels::confirm::start_telegram(
                    entry.clone(),
                    config.channels.telegram.clone(),
                    router,
                ),
                None => {
                    if entry.mark_failed("telegram", "Telegram router unavailable") {
                        entry
                            .coordinator
                            .fallback(ConfirmFallbackReason::NoAvailableChannel);
                    }
                }
            },
            "slack" => match ensure_sl_router(state, &config.channels.slack).await {
                Some(router) => crate::channels::confirm::start_slack(
                    entry.clone(),
                    config.channels.slack.clone(),
                    router,
                ),
                None => {
                    if entry.mark_failed("slack", "Slack router unavailable") {
                        entry
                            .coordinator
                            .fallback(ConfirmFallbackReason::NoAvailableChannel);
                    }
                }
            },
            "dingding" => match ensure_dd_router(
                state,
                config.channels.dingding.client_id.trim(),
                config.channels.dingding.client_secret.trim(),
            )
            .await
            {
                Some(router) => crate::channels::confirm::start_dingtalk(
                    entry.clone(),
                    config.channels.dingding.clone(),
                    router,
                ),
                None => {
                    if entry.mark_failed("dingding", "DingTalk router unavailable") {
                        entry
                            .coordinator
                            .fallback(ConfirmFallbackReason::NoAvailableChannel);
                    }
                }
            },
            "ios" => match ios_gateway(state) {
                Some(gateway) => {
                    let session = if entry.development.as_ref().is_some_and(|info| info.relay) {
                        None
                    } else {
                        ios_session_ref(
                            state,
                            AgentKind::parse(&entry.agent_kind),
                            Some(&entry.agent_session_id),
                        )
                    };
                    crate::channels::confirm::start_ios(entry.clone(), gateway, session)
                }
                None => {
                    if entry.mark_failed("ios", "iOS gateway unavailable") {
                        entry
                            .coordinator
                            .fallback(ConfirmFallbackReason::NoAvailableChannel);
                    }
                }
            },
            _ => {}
        }
    }
}

/// 通用入站监听循环（与渠道无关）：从原始消息流抽取 (发送者, 文本)，按期望发送者过滤后交 `handle_inbound`。
/// 收到 `stop`（改配置时由 `invalidate_changed_routers` 触发）或流结束（连接断开）即退出，
/// 退出时**按身份**释放监听位（不误删改配置后新建监听的认领），下次提问 / 配置变更可重建。
/// 一条经身份过滤前的入站消息（抽取器输出）。`text` 为 `None` 表示来自发送者的**非文本**消息
/// （图片/文件等）——文本走命令/引导分派，非文本仅在「无在途提问」时回引导（见 `handle_inbound`）。
struct Inbound {
    sender: String,
    text: Option<String>,
}

/// watch 卡的渠道传输：发送 / 就地编辑一张实时状态卡，屏蔽各渠道 API 与标记语言差异。
/// 渲染入口各渠道自备（飞书 `watch::card_view`+`build_watch_card`、Telegram HTML、
/// Slack Block Kit），消息 id 编码见 `WatchEntry::message_id`。
enum WatchClient {
    Feishu(crate::feishu::client::FeishuClient),
    Telegram(crate::telegram::TelegramClient),
    Slack {
        client: crate::slack::client::SlackClient,
        /// DM 频道 id（`conversations.open` 解析；同一 user 稳定）。
        dm: String,
    },
    /// 钉钉互动卡片高级版：专用 watch 模板 + 变量更新（`dingtalk/watch.rs`）。
    DingTalk(crate::dingtalk::client::DingTalkClient),
}

/// 取渠道的缓存 [`WatchClient`]（无则构建并缓存）。构建要新建 reqwest 连接池，Slack 还含
/// `open_dm` 网络调用——watch tick 每拍逐渠道重建既慢又浪费。缓存后跨拍复用（TLS keep-alive），
/// 配置变更时整体失效重建；渠道不可用 → None（不缓存，下一拍重试）。
async fn watch_client(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
) -> Option<Arc<WatchClient>> {
    if let Some(hit) = state.watch.clients.lock().unwrap().get(channel_id) {
        return Some(hit.clone());
    }
    let built = Arc::new(WatchClient::for_channel(channel_id, config).await?);
    state
        .watch
        .clients
        .lock()
        .unwrap()
        .insert(channel_id.to_string(), built.clone());
    Some(built)
}

impl WatchClient {
    /// 按渠道构造。渠道未配置/不可用 → None（该渠道订阅本拍跳过，下一拍重试）。
    async fn for_channel(channel_id: &str, config: &AppConfig) -> Option<WatchClient> {
        match channel_id {
            "feishu" => crate::feishu::client::FeishuClient::new(&config.channels.feishu)
                .ok()
                .map(WatchClient::Feishu),
            "telegram" => {
                let tg = &config.channels.telegram;
                crate::telegram::TelegramClient::new(
                    tg.bot_token.clone(),
                    tg.chat_id.clone(),
                    tg.api_base_url.clone(),
                )
                .ok()
                .map(WatchClient::Telegram)
            }
            "slack" => {
                let client = crate::slack::client::SlackClient::new(&config.channels.slack).ok()?;
                let dm = client.open_dm().await.ok()?;
                Some(WatchClient::Slack { client, dm })
            }
            "dingding" => crate::dingtalk::client::DingTalkClient::new(&config.channels.dingding)
                .ok()
                .map(WatchClient::DingTalk),
            _ => None,
        }
    }

    /// 每卡最短编辑间隔（毫秒）。Slack `chat.update` 限频更紧（Tier 3 ≈50/min），取 2s
    /// （计划 R5 定案；签名门控使实际编辑远稀于理论上限）；飞书 PATCH / Telegram
    /// editMessageText / 钉钉实例更新（PoC 实测 2s×150 连发零频控，p50 ≈60–95ms）取 1s。
    fn min_edit_interval_ms(&self) -> u64 {
        match self {
            WatchClient::Slack { .. } => 2000,
            _ => 1000,
        }
    }

    /// 发送一张新卡，返回消息 id（编码见 `WatchEntry::message_id`）。
    async fn send(
        &self,
        frame: &crate::watch::WatchFrame,
        mode: crate::watch::CardMode,
        now: u64,
        lang: Lang,
    ) -> Result<String, String> {
        match self {
            WatchClient::Feishu(c) => {
                let card = crate::feishu::card::build_watch_card(&crate::watch::card_view(
                    frame, mode, now, lang, None,
                ));
                c.send_card(&card).await.map_err(|e| e.to_string())
            }
            WatchClient::Telegram(c) => {
                // 先按 mode 取 markup（借用），再把 mode 交给渲染（CardMode 非 Copy）。
                let markup = matches!(mode, crate::watch::CardMode::Active)
                    .then(|| crate::telegram::watch::inline_keyboard(lang));
                let html = crate::telegram::watch::render_watch_html(frame, mode, now, lang);
                c.send_message(&html, Some("HTML"), markup)
                    .await
                    .map(|mid| mid.to_string())
                    .map_err(|e| e.to_string())
            }
            WatchClient::Slack { client, dm } => {
                let (blocks, fallback) =
                    crate::slack::watch::build_watch_blocks(frame, mode, now, lang, None);
                client
                    .post_message(dm, Some(&blocks), &fallback)
                    .await
                    .map_err(|e| e.to_string())
            }
            WatchClient::DingTalk(c) => {
                // 消息 id = 自铸 outTrackId（钉钉创建卡片由调用方指定实例 id，天然可编辑）。
                let otid = format!("watch-{}", uuid::Uuid::new_v4());
                let map = crate::dingtalk::watch::build_watch_param_map(frame, mode, now, lang);
                c.create_and_deliver_card(
                    &otid,
                    crate::dingtalk::watch::DEFAULT_WATCH_CARD_TEMPLATE_ID,
                    map,
                    serde_json::json!({}),
                )
                .await
                .map(|()| otid)
                .map_err(|e| e.to_string())
            }
        }
    }

    /// 就地编辑已发出的卡。`session_id`：`AutoStopped` 终态需传入以嵌入重新关注按钮。
    async fn edit(
        &self,
        message_id: &str,
        frame: &crate::watch::WatchFrame,
        mode: crate::watch::CardMode,
        now: u64,
        lang: Lang,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        match self {
            WatchClient::Feishu(c) => {
                let card = crate::feishu::card::build_watch_card(&crate::watch::card_view(
                    frame, mode, now, lang, session_id,
                ));
                c.patch_card(message_id, &card)
                    .await
                    .map_err(|e| e.to_string())
            }
            WatchClient::Telegram(c) => {
                let mid: i64 = message_id
                    .parse()
                    .map_err(|_| "bad message id".to_string())?;
                match (&mode, session_id) {
                    (crate::watch::CardMode::Final(kind), Some(_)) if kind.is_rewatchable() => {
                        let markup = crate::telegram::watch::rewatch_keyboard(kind, lang);
                        let html = crate::telegram::watch::render_watch_html(
                            frame,
                            crate::watch::CardMode::Active,
                            now,
                            lang,
                        );
                        c.edit_message_text(mid, &html, Some("HTML"), Some(markup))
                            .await
                            .map_err(|e| e.to_string())
                    }
                    _ => {
                        let markup = matches!(mode, crate::watch::CardMode::Active)
                            .then(|| crate::telegram::watch::inline_keyboard(lang));
                        let html =
                            crate::telegram::watch::render_watch_html(frame, mode, now, lang);
                        c.edit_message_text(mid, &html, Some("HTML"), markup)
                            .await
                            .map_err(|e| e.to_string())
                    }
                }
            }
            WatchClient::Slack { client, dm } => {
                let (blocks, fallback) =
                    crate::slack::watch::build_watch_blocks(frame, mode, now, lang, session_id);
                client
                    .update_message(dm, message_id, Some(&blocks), &fallback)
                    .await
                    .map_err(|e| e.to_string())
            }
            WatchClient::DingTalk(c) => {
                let map = crate::dingtalk::watch::build_watch_param_map(frame, mode, now, lang);
                c.update_card_private(message_id, map, serde_json::json!({}))
                    .await
                    .map_err(|e| e.to_string())
            }
        }
    }
}

/// watch 按钮语义（渠道无关）。
enum WatchBtn {
    Unwatch,
    Refresh,
}

/// 当前已建连且存活的 IM 长连接名（供 `daemon status` 展示）。
///
/// Synchronous on purpose: this answers `Status`, which must come back even while a router is
/// still connecting, so it only reads what the slots already hold.
fn active_im_connections(state: &ServerState) -> Vec<String> {
    let mut v = Vec::new();
    if state.dd_router.current().is_some_and(|r| r.is_alive()) {
        v.push("dingtalk".to_string());
    }
    if state.fs_router.current().is_some_and(|r| r.is_alive()) {
        v.push("feishu".to_string());
    }
    if state.tg_router.current().is_some_and(|r| r.is_alive()) {
        v.push("telegram".to_string());
    }
    if state.sl_router.current().is_some_and(|r| r.is_alive()) {
        v.push("slack".to_string());
    }
    v
}

/// Popup 渠道是否应当投放。显示环境显式传入，便于覆盖完整真值表。
fn popup_should_dispatch(config: &AppConfig, display_available: bool) -> bool {
    config.channels.popup.enabled && display_available
}

/// 配置上是否需要预热 Popup。Popup 渠道关闭时不应保留隐藏 WebView。
fn popup_prewarm_requested(config: &AppConfig) -> bool {
    config.channels.popup.enabled && config.general.popup_prewarm
}

/// 弹窗预热是否启用（配置开关，读最近一次配置快照，无磁盘 I/O）。
fn warm_enabled(state: &Arc<ServerState>) -> bool {
    state
        .config
        .lock()
        .map(|c| popup_prewarm_requested(&c))
        .unwrap_or(false)
}

/// 方案6 弹窗派发：优先领用热池中的预热弹窗（把请求 entry 交给其 holder 任务，秒级上屏）；
/// 池空 / 开关关 / 无显示 / holder 已死 → 回退冷 spawn。返回弹窗是否成功就绪。
fn dispatch_popup(
    entry: &Arc<request::RequestEntry>,
    state: &Arc<ServerState>,
    perf_id: &str,
    perf_autodismiss: bool,
) -> bool {
    // Recovery repair may probe a missing popup before any promotion.
    if entry.supervised_by.lock().unwrap().is_some() {
        return false;
    }
    dispatch_interaction_popup(
        InteractionEntry::Ask(entry.clone()),
        state,
        perf_id,
        perf_autodismiss,
    )
}

fn dispatch_interaction_popup(
    entry: InteractionEntry,
    state: &Arc<ServerState>,
    perf_id: &str,
    _perf_autodismiss: bool,
) -> bool {
    if inbox::retained_popup(&entry) {
        return true;
    }
    // Independent window mode is retired (Phase 1 soft sunset): all new popup requests route
    // to the merged Popup Host regardless of any legacy channels.popup.windowMode setting.
    crate::perf::mark(perf_id, "dmn.assigned");
    dispatch_inbox_popup(entry, state)
}

fn maybe_topup_warm(state: &Arc<ServerState>) {
    prewarm_inbox(state);
}

fn recycle_warm(state: &Arc<ServerState>) {
    recycle_inbox(state);
}

fn cleanup() {
    #[cfg(unix)]
    let _ = std::fs::remove_file(transport::socket_path());
    let _ = std::fs::remove_file(lifecycle::meta_path());
}

/// 临时产物保留时长：消费者(AI)在 CLI 退出后才读图片路径，留足窗口避免误删刚产出的文件。
const TEMP_MAX_AGE: Duration = Duration::from_secs(24 * 3600);

/// 清理 `temp/askhuman/<id>/` 中超过 `TEMP_MAX_AGE` 未改动的目录（A10，启动 + 每小时）。
fn cleanup_temp_dirs() {
    let base = std::env::temp_dir().join("askhuman");
    cleanup_temp_dirs_in(&base, TEMP_MAX_AGE);
}

fn cleanup_temp_dirs_in(base: &std::path::Path, max_age: Duration) {
    let Ok(base_meta) = std::fs::symlink_metadata(base) else {
        return;
    };
    if base_meta.file_type().is_symlink() || !base_meta.is_dir() {
        return;
    }
    #[cfg(unix)]
    let current_uid = {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid()` is always safe to call and has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if base_meta.uid() != uid {
            return;
        }
        uid
    };
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    let now = SystemTime::now();
    for e in entries.flatten() {
        let p = e.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != current_uid {
                continue;
            }
        }
        let age = meta
            .modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok());
        if matches!(age, Some(a) if a >= max_age) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

// A notification preference update needs delivery but no window rebuild.
fn inbox_chrome_changed(old: &AppConfig, new: &AppConfig) -> bool {
    old.general.new_window_design != new.general.new_window_design
        || old.experimental.inbox_mini_style != new.experimental.inbox_mini_style
        || old.experimental.inbox_raise_on_ask != new.experimental.inbox_raise_on_ask
}

fn broadcast_popup_config(
    state: &Arc<ServerState>,
    general: Option<serde_json::Value>,
    inbox: &ExperimentalConfig,
) {
    let mut general = general.unwrap_or(serde_json::Value::Null);
    general["inboxRaiseOnAsk"] = serde_json::json!(inbox.inbox_raise_on_ask);
    general["inboxMiniStyle"] = serde_json::json!(inbox.inbox_mini_style);
    general["inboxSystemNotifications"] = serde_json::json!(inbox.inbox_system_notifications);
    broadcast_popup_state(state, ServerMsg::ConfigChanged { general });
}

fn sync_warm_host(state: &Arc<ServerState>, rebuild: bool) {
    if warm_enabled(state) {
        if rebuild {
            recycle_warm(state);
        }
        maybe_topup_warm(state);
    } else {
        recycle_warm(state);
    }
}

/// Fast path for hot callers: check `config.json` metadata (~2us) and refresh inbox and routing preferences
/// immediately when Settings or CLI wrote a newer file before FSEvents delivered the watch event.
fn refresh_inbox_config_if_disk_changed(state: &Arc<ServerState>) {
    let Some(disk_stamp) = read_config_file_stamp() else {
        return;
    };
    if *state.config_file_stamp.lock().unwrap() == Some(disk_stamp) {
        return;
    }
    let _ = refresh_inbox_config_from_disk(state);
}

/// Leave credentials and unrelated preferences to the full config watcher.
fn refresh_inbox_config_from_disk(state: &Arc<ServerState>) -> AppConfig {
    let stamp = read_config_file_stamp();
    let disk = AppConfig::load_without_secrets();
    if stamp.is_some() {
        *state.config_file_stamp.lock().unwrap() = stamp;
    }
    // Settings sends Status after saving. Switch routing before the debounced watcher runs.
    let previous = std::mem::replace(
        &mut state.config.lock().unwrap().agent_collaboration,
        disk.agent_collaboration.clone(),
    );
    if previous.enabled && !disk.agent_collaboration.enabled {
        collab::promote_all_supervised_to_human(state);
    }
    let (general, inbox_changed) = {
        let mut config = state.config.lock().unwrap();
        let inbox_changed = inbox_chrome_changed(&config, &disk);
        let terminal_changed = config.agent_tasks.terminal != disk.agent_tasks.terminal;
        if !inbox_changed
            && config.experimental.inbox_system_notifications
                == disk.experimental.inbox_system_notifications
            && !terminal_changed
        {
            return disk;
        }
        config.general.new_window_design = disk.general.new_window_design;
        config.agent_tasks.terminal = disk.agent_tasks.terminal;
        let inbox = &mut config.experimental;
        inbox.inbox_mini_style = disk.experimental.inbox_mini_style;
        inbox.inbox_raise_on_ask = disk.experimental.inbox_raise_on_ask;
        inbox.inbox_system_notifications = disk.experimental.inbox_system_notifications;
        (serde_json::to_value(&config.general).ok(), inbox_changed)
    };
    broadcast_popup_config(state, general, &disk.experimental);
    if cfg!(target_os = "macos") && inbox_changed {
        sync_warm_host(state, true);
    }
    disk
}

/// Debounced `config.json` change handler: reload config and synchronize only changed domains.
async fn on_config_changed(state: &Arc<ServerState>) {
    let stamp = read_config_file_stamp();
    let new = crate::development::channel_safety::runtime_config(AppConfig::load());
    if stamp.is_some() {
        *state.config_file_stamp.lock().unwrap() = stamp;
    }
    // Publish before invalidating: a request that reads the configuration after the routers were
    // invalidated must see the new credentials, never connect with the old ones.
    let old = std::mem::replace(&mut *state.config.lock().unwrap(), new.clone());
    if old.agent_collaboration.enabled && !new.agent_collaboration.enabled {
        collab::promote_all_supervised_to_human(state);
    }
    let old_general = serde_json::to_value(&old.general).ok();
    let new_general = serde_json::to_value(&new.general).ok();
    let general_changed = old_general != new_general;
    let channels_changed =
        serde_json::to_value(&old.channels).ok() != serde_json::to_value(&new.channels).ok();
    if channels_changed {
        invalidate_changed_routers(state, &old, &new);
        // Cached watch transport clients hold channel credentials; clear only when channels changed.
        state.watch.clients.lock().unwrap().clear();
        ensure_inbound_listeners(state).await;
        ensure_ios_gateway(state).await;
        if old.channels.ios.mac_name != new.channels.ios.mac_name
            || old.channels.ios.mac_icon != new.channels.ios.mac_icon
        {
            ios_multiplex::RemoteBridge::publish_hosts(state);
        }
    }
    let inbox_changed = inbox_chrome_changed(&old, &new);
    let notifications_changed =
        old.experimental.inbox_system_notifications != new.experimental.inbox_system_notifications;
    let terminal_changed = old.agent_tasks.terminal != new.agent_tasks.terminal;
    if general_changed || inbox_changed || notifications_changed || terminal_changed {
        broadcast_popup_config(state, new_general, &new.experimental);
    }
    if old.general.menu_bar_icon != new.general.menu_bar_icon
        || old.general.daemon_lifecycle != new.general.daemon_lifecycle
    {
        maybe_spawn_gui_host(&new);
    }
    // 方案6：弹窗预热开关随配置热切换——开则补热（self-gated），关则回收现有热实例。
    // window_effect 变更时也必须回收：热进程建窗材质在 spawn 时固化，
    // 待命期切到 Blur 若仍领用旧进程且上屏只挂玻璃，会半透明无材质。重建后按新效果 apply_surface。
    let effect_changed = old.general.window_effect != new.general.window_effect;
    // Tauri fixes macOS traffic light placement when the webview window is built.
    let chrome_changed = cfg!(target_os = "macos") && inbox_changed;
    if general_changed || channels_changed || chrome_changed {
        sync_warm_host(state, effect_changed || chrome_changed);
    }
    if old.general.daemon_lifecycle != new.general.daemon_lifecycle {
        sync_daemon_login_item();
    }
    log("config reloaded");
}

/// A failed login item update must be visible without interrupting an active daemon.
fn sync_daemon_login_item() {
    let keep_alive = crate::config::AppConfig::load_without_secrets()
        .general
        .daemon_lifecycle
        == crate::config::DaemonLifecycleMode::KeepAlive;
    if let Err(error) = crate::integrations::login_item::sync_daemon(keep_alive) {
        log(&format!("could not sync daemon login item: {error}"));
    }
}

/// 比对新旧配置：凭据变更或渠道被禁用 → 丢弃对应缓存 Router（惰性失效，Q1）+ 停掉旧入站监听。
///
/// 进行中的请求仍持有自己的 Router `Arc` 克隆，故其连接保留到该请求结束；
/// 下一个请求会经 `ensure_*_router` 用新配置重连。注意：若仅改了同 client_id 的 secret，
/// 且旧请求未结束时新请求又到达，可能短暂出现两条同 client_id 连接（平台会踢掉旧的）——
/// 属配置在「问题进行中」被改动的少见边角，可接受。
///
/// 入站监听单独处理：除凭据变更（连带 Router）外，**收件人 id 变更**（feishu open_id /
/// dingding·slack user_id / telegram chat_id，即监听的 expected_sender）也需停旧监听——否则监听
/// 仍用旧过滤条件绑在旧连接上，`on_config_changed` 随后会按新配置重建（`stop_listener` 释放认领）。
fn invalidate_changed_routers(state: &Arc<ServerState>, old: &AppConfig, new: &AppConfig) {
    let dd_router_changed = !crate::app::is_dingding_active(new)
        || old.channels.dingding.client_id != new.channels.dingding.client_id
        || old.channels.dingding.client_secret != new.channels.dingding.client_secret;
    if dd_router_changed {
        state.dd_router.invalidate();
    }
    if dd_router_changed || old.channels.dingding.user_id != new.channels.dingding.user_id {
        stop_listener(state, "dingding");
    }

    let fs_router_changed = !crate::app::is_feishu_active(new)
        || old.channels.feishu.app_id != new.channels.feishu.app_id
        || old.channels.feishu.app_secret != new.channels.feishu.app_secret
        || old.channels.feishu.base_url != new.channels.feishu.base_url;
    if fs_router_changed {
        crate::feishu::token::invalidate_credentials(
            &old.channels.feishu.base_url,
            &old.channels.feishu.app_id,
            &old.channels.feishu.app_secret,
        );
        state.fs_router.invalidate();
    }
    if fs_router_changed || old.channels.feishu.open_id != new.channels.feishu.open_id {
        stop_listener(state, "feishu");
    }

    let tg_router_changed = !crate::app::is_telegram_active(new)
        || old.channels.telegram.bot_token != new.channels.telegram.bot_token
        || old.channels.telegram.api_base_url != new.channels.telegram.api_base_url;
    if tg_router_changed {
        state.tg_router.invalidate();
    }
    if tg_router_changed || old.channels.telegram.chat_id != new.channels.telegram.chat_id {
        stop_listener(state, "telegram");
    }

    let sl_router_changed = !crate::app::is_slack_active(new)
        || old.channels.slack.bot_token != new.channels.slack.bot_token
        || old.channels.slack.app_token != new.channels.slack.app_token;
    if sl_router_changed {
        state.sl_router.invalidate();
    }
    if sl_router_changed || old.channels.slack.user_id != new.channels.slack.user_id {
        stop_listener(state, "slack");
    }
}

/// 停掉某渠道的入站监听（改配置时）：take 出其 stop 并 notify——旧任务随即退出、认领立即释放，
/// 供 `ensure_inbound_listeners` 按新配置重建。无监听时为 no-op。
fn stop_listener(state: &Arc<ServerState>, id: &str) {
    if let Some(stop) = state.inbound_listeners.take(id) {
        stop.notify_one();
    }
}

// —— start / stop / restart / status / logs：作为客户端操作 Daemon ——

fn start_cmd() -> i32 {
    block_on(async {
        match client::ensure_running().await {
            Ok(()) => {
                match client::request_status().await {
                    Some(info) => print_status(&info),
                    None => println!("askhuman daemon: running"),
                }
                0
            }
            Err(e) => {
                eprintln!("failed to start daemon: {}", e);
                1
            }
        }
    })
}

fn stop_cmd(force: bool) -> i32 {
    restart_guard::clear();
    // Which process launchd runs for this instance, read before the stop: see `release_stopped_instance_job`.
    let stopping = super::spawn::instance_job_pid();
    block_on(async {
        let before = if force {
            None
        } else {
            client::request_status().await
        };
        if !client::request_stop(force).await {
            // `false` is also what a daemon that accepts the connection and never answers gives,
            // and that one is running: only a status probe that finds nothing listening says
            // "not running".
            if client::request_status_result()
                .await
                .is_err_and(|error| error.kind() == std::io::ErrorKind::TimedOut)
            {
                eprintln!(
                    "askhuman daemon: running but not answering, so it cannot be asked to stop{}",
                    if cfg!(target_os = "macos") {
                        "; `AskHuman daemon restart` replaces it"
                    } else {
                        ""
                    }
                );
                return 1;
            }
            // Nothing answers, but an earlier stop or an idle exit may have left the instance's launchd job registered.
            // Whatever process the job lists is not one that was stopped just now, so it is not named.
            super::spawn::release_stopped_instance_job(None);
            println!("askhuman daemon: not running");
            return 0;
        }
        println!("askhuman daemon: stopping");
        if matches!(
            wait_stopped(force, before).await,
            StopWaitOutcome::SupersededByRestart
        ) {
            eprintln!("askhuman daemon: stop was superseded by a restart; daemon is still running");
            return 1;
        }
        super::spawn::release_stopped_instance_job(stopping);
        println!("askhuman daemon: stopped");
        0
    })
}

fn restart_cmd(force: bool) -> i32 {
    if !force {
        use client::DaemonRestartOutcome::*;
        return match block_on(client::restart_daemon_graceful()) {
            Restarted => {
                println!("askhuman daemon: restarted");
                0
            }
            Deferred {
                reason,
                active_requests,
            } => {
                eprintln!("askhuman daemon: update deferred ({reason}; {active_requests} active request(s)); the daemon remains active for new requests and will switch automatically once they finish (use --force to restart now, interrupting them)");
                75
            }
            Blocked {
                reason,
                active_requests,
                draining,
            } => {
                let force_hint = if reason.contains("--force") {
                    ""
                } else if active_requests > 0 {
                    " (use --force to restart now, interrupting them)"
                } else {
                    " (use --force to force a restart)"
                };
                if draining {
                    eprintln!("askhuman daemon: cannot restart ({reason}){force_hint}");
                } else if active_requests > 0 {
                    eprintln!("askhuman daemon: cannot restart without interrupting {active_requests} active request(s) ({reason}); the daemon remains active for new requests{force_hint}");
                } else {
                    eprintln!("askhuman daemon: restart failed ({reason}){force_hint}");
                }
                1
            }
        };
    }
    // An explicit restart starts over: forget which binaries swapped the daemon so far, otherwise
    // the new daemon would re-enter the hold it was restarted to leave.
    restart_guard::clear();
    block_on(async {
        if client::request_stop(true).await {
            wait_stopped(true, None).await;
        }
        match client::ensure_running().await {
            Ok(()) => {
                println!("askhuman daemon: restarted");
                0
            }
            Err(e) => {
                eprintln!("failed to restart daemon: {}", e);
                1
            }
        }
    })
}

enum StopWaitOutcome {
    Stopped,
    SupersededByRestart,
}

/// 等 Daemon 下线。force：限时即可；graceful：可能在排空（等在途请求完结），
/// 无限等待并周期性打印进度与强制提示。
///
/// "Down" is judged per instance: the daemon we asked to stop is gone once nothing accepts on its
/// endpoint *or a different pid answers*. Another client routinely spawns the successor within a
/// second of the old one exiting, and a loop keyed on connectivity alone would then spin forever
/// (silently, as the successor is not draining).
async fn wait_stopped(force: bool, before: Option<StatusInfo>) -> StopWaitOutcome {
    if force {
        client::wait_until_down(Duration::from_secs(5)).await;
        return StopWaitOutcome::Stopped;
    }
    // The pid and instance id captured before or immediately after Stop. A newer daemon sets
    // `draining=true` before replying `Stopping`, so any non-draining status afterwards means a
    // restart superseded this stop.
    let initial = match before {
        Some(info) => Some(info),
        None => client::request_status().await,
    };
    let initial_pid = initial.as_ref().map(|info| info.pid);
    let initial_instance_id = initial.as_ref().and_then(|info| info.instance_id.clone());
    let mut saw_draining =
        initial_instance_id.is_some() || initial.as_ref().is_some_and(|info| info.draining);
    let mut last_hint: Option<Instant> = None;
    loop {
        match client::request_status().await {
            // Silent or socket missing: wait out shutdown cleanup and any in-flight exec handoff
            // so we never treat a live restart's brief socket unlink as a completed stop.
            None => {
                let lock_free = matches!(lifecycle::acquire_lock(), Ok(Some(_)));
                if transport::connect().await.is_err()
                    && lock_free
                    && !super::handoff::active_handoff()
                {
                    return StopWaitOutcome::Stopped;
                }
            }
            // Another instance answers (any, if the one asked to stop had gone silent before): it took over.
            Some(info) if Some(info.pid) != initial_pid => return StopWaitOutcome::Stopped,
            Some(info)
                if (saw_draining && !info.draining)
                    || (initial_instance_id.is_some()
                        && info.instance_id != initial_instance_id) =>
            {
                return StopWaitOutcome::SupersededByRestart
            }
            Some(info) => {
                if info.draining {
                    saw_draining = true;
                }
                if info.draining && last_hint.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                {
                    eprintln!(
                        "askhuman daemon: draining ({} active request(s) left); waiting… (use --force to terminate now)",
                        info.active_requests
                    );
                    last_hint = Some(Instant::now());
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn status_cmd() -> i32 {
    block_on(async {
        match client::request_status_result().await {
            Ok(Some(info)) => {
                print_status(&info);
                0
            }
            Ok(None) => {
                println!("askhuman daemon: not running");
                1
            }
            Err(error) => {
                eprintln!(
                    "askhuman: {}",
                    client::diagnostics::status_unavailable(&error, Lang::En)
                );
                1
            }
        }
    })
}

fn logs_cmd() -> i32 {
    let p = lifecycle::log_path();
    println!("daemon log: {}", p.display());
    println!("(tip: tail -f {})", p.display());
    0
}

fn print_status(info: &StatusInfo) {
    println!("askhuman daemon: running");
    println!("  pid        {}", info.pid);
    println!(
        "  version    {} (protocol {})",
        info.version, info.protocol_version
    );
    println!("  uptime     {}s", info.uptime_secs);
    println!("  socket     {}", info.socket);
    // Which copy of AskHuman this daemon runs: with several installed it is the first thing to
    // check when requests keep landing on an unexpected version.
    if !info.exe_path.is_empty() {
        match &info.fingerprint {
            Some(fp) => println!("  binary     {} (fp {})", info.exe_path, fp.short()),
            None => println!("  binary     {}", info.exe_path),
        }
    }
    println!(
        "  requests   {} active{}",
        info.active_requests,
        if info.draining { " (draining)" } else { "" }
    );
    let im = if info.im_connections.is_empty() {
        "none".to_string()
    } else {
        info.im_connections.join(", ")
    };
    println!("  im conns   {}", im);
    if let Some(conflict) = &info.binary_conflict {
        let minutes = now_ms().saturating_sub(conflict.since_ms) / 60_000;
        println!(
            "  warning    another AskHuman binary is sharing this daemon since {} min ago: {} \
             (automatic replacement paused; `AskHuman doctor` lists the installed copies, \
             `AskHuman daemon restart` ends the pause)",
            minutes,
            conflict.client_summary(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        agent_kind_for_im, development_popup_enabled, idle_exit_due, marks_session_working,
        pending_launch_cwd, pending_launch_matches, popup_prewarm_requested, popup_should_dispatch,
        scoped_candidates, select_im_delivery_candidates, task_workspace_options,
        update_snapshot_from_state, with_ios, InboundRegistry, PendingLaunchWatch,
    };
    use crate::agents::AgentKind;
    use crate::config::AppConfig;
    use crate::i18n::Lang;
    use std::sync::Arc;
    use std::sync::Mutex;

    #[tokio::test]
    async fn cancelled_drain_invalidates_the_only_watchdog() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        begin_drain(&state);
        let generation = state.drain_generation.load(Ordering::SeqCst);
        begin_drain(&state);
        assert_eq!(state.drain_generation.load(Ordering::SeqCst), generation);
        cancel_drain(&state);
        assert!(!state.draining.load(Ordering::SeqCst));
        assert!(!state.drain_watch_started.load(Ordering::SeqCst));
        assert_ne!(state.drain_generation.load(Ordering::SeqCst), generation);
        tokio::task::yield_now().await;
        tokio::select! {
            biased;
            _ = state.shutdown.notified() => panic!("cancelled drain requested shutdown"),
            _ = std::future::ready(()) => {}
        }
    }

    #[test]
    fn daemon_help_precedes_argument_validation_and_execution() {
        for word in ["help", "-h", "--help"] {
            assert_eq!(super::dispatch(&[word.into()]), 0);
        }
        for flag in ["--help", "-h"] {
            assert_eq!(super::dispatch(&["restart".into(), flag.into()]), 0);
        }
        assert_eq!(super::dispatch(&["status".into(), "--unknown".into()]), 1);
    }

    #[tokio::test]
    async fn an_interrupted_ask_warns_before_the_empty_final_frame() {
        use crate::ipc::{read_msg, ServerMsg};
        let (client, daemon) = tokio::io::duplex(1024);
        let mut reader = tokio::io::BufReader::new(client);
        let mut writer: super::Writer = Box::new(daemon);
        assert!(
            super::write_ask_outcome(&mut writer, super::interrupted_ask("Channel closed")).await
        );
        let Some(ServerMsg::Warn { text }) = read_msg(&mut reader).await.unwrap() else {
            panic!("missing warning");
        };
        assert!(text.contains("Channel closed") && text.contains("show_last"));
        assert!(text.contains("delivered"));
        assert!(matches!(read_msg(&mut reader).await.unwrap(),
            Some(ServerMsg::Final { stdout, exit_code: 3 }) if stdout.is_empty()));
    }

    #[tokio::test]
    async fn a_closed_legacy_connection_does_not_acknowledge_the_final_answer() {
        let (client, daemon) = tokio::io::duplex(1024);
        let mut writer: super::Writer = Box::new(daemon);
        drop(client);
        let answer = crate::app::RenderOutcome {
            stdout: "answer with input".into(),
            stderr: None,
            exit_code: 0,
        };
        assert!(!super::write_ask_outcome(&mut writer, answer).await);
    }

    fn interject_task(whats_next: bool) -> crate::ipc::TaskRequest {
        serde_json::from_value(serde_json::json!({
            "message": {"text": "Question"},
            "questions": [{"message": "Question", "predefinedOptions": []}],
            "isMarkdown": false,
            "source": "test",
            "lang": "en",
            "agentKind": "claude",
            "agentSessionId": "session",
            "whatsNext": whats_next,
        }))
        .unwrap()
    }

    fn interject_recovery(
        dir: &std::path::Path,
        task: &crate::ipc::TaskRequest,
    ) -> Arc<crate::daemon::recovery::RequestContext> {
        interject_recovery_with_call(dir, task, &crate::daemon::recovery::Call::new())
    }

    fn interject_recovery_with_call(
        dir: &std::path::Path,
        task: &crate::ipc::TaskRequest,
        call: &crate::daemon::recovery::Call,
    ) -> Arc<crate::daemon::recovery::RequestContext> {
        use crate::daemon::recovery::{Request, RequestContext, Store, Task};
        let id = uuid::Uuid::new_v4().to_string();
        let store = Arc::new(Store::open(&dir.join("requests.sqlite3")).unwrap());
        store
            .accept(
                &Request {
                    id: id.clone(),
                    task: Task::Ask(Box::new(task.clone())),
                    show: None,
                    created_at_ms: 123,
                },
                call,
                "test",
            )
            .unwrap();
        RequestContext::new(store, id, false)
    }

    fn interject_coordinator(
        state: &Arc<super::ServerState>,
        task: &crate::ipc::TaskRequest,
        recovery: Option<Arc<crate::daemon::recovery::RequestContext>>,
    ) -> (
        Arc<crate::app::coordinator::Coordinator>,
        tokio::sync::mpsc::UnboundedReceiver<crate::app::RenderOutcome>,
    ) {
        use crate::app::coordinator::Coordinator;
        let mut request = crate::models::AskRequest::new(
            task.message.clone(),
            task.questions.clone(),
            task.is_markdown,
        );
        let saved_decision = recovery.as_ref().and_then(|context| {
            context
                .store
                .request(&context.id)
                .unwrap()
                .unwrap()
                .decision
        });
        request.recovery = recovery;
        request.whats_next = task.whats_next;
        request.output_format = task.output_format;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = Coordinator::new_ipc(
            request,
            Lang::En,
            tx,
            String::new(),
            String::new(),
            Default::default(),
            false,
        );
        if let Some(source) =
            super::SessionInterjections::for_task(state, task, saved_decision.as_ref())
        {
            coordinator.set_interjection_source(source);
        }
        (coordinator, rx)
    }

    fn interject_answer() -> crate::models::ChannelResult {
        crate::models::ChannelResult {
            action: crate::models::ChannelAction::Send,
            ..crate::models::ChannelResult::cancel("popup")
        }
    }

    /// A card the daemon holds for the person has no caller waiting, yet ending the daemon would
    /// take it off every screen. Waiting for the person is activity, and the idle wait starts again
    /// once the last card has gone.
    #[test]
    fn a_card_waiting_for_the_person_keeps_the_daemon_from_idling_out() {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        // The fixture counts one connection; nothing else asks anything of the daemon.
        state.active.store(0, Ordering::SeqCst);
        let timeout = Duration::from_secs(300);
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(3_600))
            .expect("the machine has been up for an hour");
        let quiet_for_an_hour = || state.idle.lock().unwrap().last_active = long_ago;

        quiet_for_an_hour();
        assert!(
            idle_exit_due(&state, timeout),
            "nothing asks anything of the daemon"
        );
        // Not yet: the daemon was active a moment ago.
        state.idle.lock().unwrap().last_active = Instant::now();
        assert!(!idle_exit_due(&state, timeout));

        // The cards the daemon keeps: a note, a report, a todo's question, an Agent's failure.
        for key in [
            "note/original",
            "cursor-away-report/session",
            "todo-question/todo/item",
            "failure:claude:session:error",
        ] {
            let mut task = interject_task(false);
            task.native_request_id = Some(key.into());
            let (card, _outcome) = state.registry.create(task, None);
            assert!(card.held, "{key}: no caller waits for it");
            assert_eq!(state.registry.active_count(), 0, "{key}");

            quiet_for_an_hour();
            assert!(
                !idle_exit_due(&state, timeout),
                "{key}: the card waits for the person"
            );

            state.registry.remove(&card.request_id);
            assert!(
                !idle_exit_due(&state, timeout),
                "{key}: the idle wait starts once the card has gone"
            );
            quiet_for_an_hour();
            assert!(idle_exit_due(&state, timeout), "{key}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_deferred_replacement_cannot_close_feishu_admission_on_idle_timeout() {
        use super::super::handoff::Intent;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        assert!(idle_exit_due(&state, Duration::ZERO));
        super::request_exit(&state, Intent::ReplaceOwnBinary);
        assert!(!super::begin_idle_exit(&state, Duration::ZERO));
        assert!(!state.closing.load(Ordering::SeqCst));
        let request = state.begin_feishu_request("feishu").unwrap().unwrap();

        // Incompatible replacement, no drain. A later expiry can still win.
        state.exit_intent.lock().unwrap().clear_to_exit();
        assert!(!super::begin_idle_exit(&state, Duration::ZERO));
        drop(request);
        assert!(super::begin_idle_exit(&state, Duration::ZERO));
        assert!(state.closing.load(Ordering::SeqCst));
        assert!(state.begin_feishu_request("feishu").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn automatic_exit_and_feishu_admission_have_one_order() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let command = state.begin_feishu_request("feishu").unwrap().unwrap();
        assert!(!super::begin_idle_exit(&state, Duration::ZERO));
        let receipt = state.begin_feishu_request("feishu").unwrap().unwrap();
        drop(command);
        assert!(!super::begin_idle_exit(&state, Duration::ZERO));
        drop(receipt);

        // The listener can still be connected while old cards are finalized.
        assert!(super::begin_idle_exit(&state, Duration::ZERO));
        assert!(state.begin_feishu_request("feishu").is_err());
        assert!(state.begin_feishu_request("slack").unwrap().is_none());
        assert_eq!(state.active.load(Ordering::SeqCst), 0);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_detached_receipt_holds_idle_exit_until_completion_or_cancellation() {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let timeout = Duration::from_secs(60);
        let expire = || state.idle.lock().unwrap().last_active = Instant::now() - timeout;
        assert!(state.begin_feishu_request("slack").unwrap().is_none());
        for cancel in [false, true] {
            expire();
            assert!(idle_exit_due(&state, timeout));
            let command = state.begin_feishu_request("feishu").unwrap().unwrap();
            let receipt = state.begin_feishu_request("feishu").unwrap().unwrap();
            let (finish, waiting) = tokio::sync::oneshot::channel::<()>();
            let task = tokio::spawn(async move {
                let _receipt = receipt;
                waiting.await.unwrap();
            });
            drop(command);
            // The receipt already counts before the executor first polls its task.
            expire();
            assert!(!idle_exit_due(&state, timeout));
            assert_eq!(state.registry.active_count(), 0);
            assert!(super::replacement_drain_ready(&state));
            if cancel {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                finish.send(()).unwrap();
                task.await.unwrap();
            }
            assert!(idle_exit_due(&state, Duration::ZERO));
            assert!(
                !idle_exit_due(&state, timeout),
                "the idle wait starts again"
            );
            expire();
            assert!(idle_exit_due(&state, timeout));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn identified_codex_poll_writes_before_metadata_lookup() {
        use crate::agents::{result::observation, LifecycleEvent};
        use crate::ipc::{read_msg, InterjectAction, ServerMsg};
        use std::future::Future;
        use std::task::{Context, Waker};

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let sid = "test/first-tool";
        let report = observation(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({"turn_id": "first"})),
        );
        state.agents.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            0,
            Some(&report),
        );
        state.interject.append(sid, "queued", vec![], None);
        // A zero hint records a cache miss without walking any real process.
        let request = serde_json::json!({
            "type": "agentEvent", "agent": "codex", "session_id": sid,
            "event": "activity", "interject_poll": true, "hint_pid": 0,
            "cwd": "/example/project", "tool": {"phase": "pre", "name": "Read"},
            "observation": {"turnId": "first", "toolStarted": true}
        });
        let mut reader: super::Reader = Box::new(std::io::Cursor::new(format!("{request}\n")));
        // Stop inside write_all on the very first frame. No timers or competing tasks.
        let (response, server) = tokio::io::duplex(1);
        let mut writer: super::Writer = Box::new(server);
        let mut serving = Box::pin(super::control_loop(&mut reader, &mut writer, &state));
        assert!(serving
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(!state.agents.has_cached_pid_lookup(sid, 0));
        assert!(state.agents.snapshot()[0]["cwd"].is_null());

        let mut response = tokio::io::BufReader::new(response);
        let (_, frame) = tokio::join!(serving, read_msg(&mut response));
        assert!(matches!(
            frame.unwrap(),
            Some(ServerMsg::InterjectDecision {
                action: InterjectAction::Message, text, ..
            }) if text == "queued"
        ));
        assert!(state.agents.has_cached_pid_lookup(sid, 0));
        let snapshot = state.agents.snapshot();
        assert_eq!(snapshot[0]["cwd"], "/example/project");
        assert_eq!(snapshot[0]["currentTool"]["name"], "Read");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn late_codex_tool_poll_cannot_read_the_next_turns_interjection() {
        use crate::agents::{result::observation, LifecycleEvent};
        use crate::ipc::{read_msg, InterjectAction, ServerMsg};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let sid = "test/late-tool";
        for (event, turn) in [
            (LifecycleEvent::TurnStart, "old"),
            (LifecycleEvent::TurnEnd, "old"),
            (LifecycleEvent::TurnStart, "current"),
        ] {
            let report = observation(AgentKind::Codex, event, Some(&json!({"turn_id": turn})));
            assert!(
                state
                    .agents
                    .apply_observed(AgentKind::Codex, event, sid, None, None, 0, Some(&report))
                    .accepted
            );
        }
        state.interject.append_feishu(sid, "new turn only", "owner");
        for (turn, tool, subagent, expected) in [
            ("old", "Late", false, InterjectAction::None),
            ("different", "Other", false, InterjectAction::None),
            ("current", "Child", true, InterjectAction::None),
            ("current", "Read", false, InterjectAction::Message),
            ("current", "Grep", false, InterjectAction::None),
        ] {
            let request = json!({
                "type": "agentEvent", "agent": "codex", "session_id": sid,
                "event": "activity", "interject_poll": true,
                "tool": {"phase": "pre", "name": tool},
                "observation": {"turnId": turn, "toolStarted": true, "subagent": subagent}
            });
            let mut reader: super::Reader = Box::new(std::io::Cursor::new(format!("{request}\n")));
            let (response, server) = tokio::io::duplex(4096);
            let mut writer: super::Writer = Box::new(server);
            let control = super::control_loop(&mut reader, &mut writer, &state).await;
            assert!(matches!(control, super::Control::Closed));
            drop(writer);
            let mut response = tokio::io::BufReader::new(response);
            let Some(ServerMsg::InterjectDecision { action, text, .. }) =
                read_msg(&mut response).await.unwrap()
            else {
                panic!("missing interjection decision")
            };
            assert_eq!(action, expected);
            assert!(
                read_msg::<_, ServerMsg>(&mut response)
                    .await
                    .unwrap()
                    .is_none(),
                "duplicate hook response"
            );
            let delivered = expected == InterjectAction::Message;
            assert_eq!(text, if delivered { "new turn only" } else { "" });
            let current = turn == "current" && !subagent;
            assert_eq!(state.interject.pending_count(sid), usize::from(!current));
            assert_eq!(
                state.interject_receipt_trace.lock().unwrap().len(),
                usize::from(current)
            );
            assert_eq!(
                state.agents.snapshot()[0]["currentTool"]["name"].as_str(),
                current.then_some(tool)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_read_receipt_keeps_the_daemon_active_after_the_hook_consumes_the_queue() {
        use crate::ipc::{read_msg, InterjectAction, ServerMsg};
        use http_body_util::{BodyExt, Full};
        use hyper::{body::Incoming, service::service_fn, Request, Response};
        use hyper_util::rt::TokioIo;
        use serde_json::Value;
        use std::convert::Infallible;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        {
            let mut config = state.config.lock().unwrap();
            let bot = &mut config.channels.feishu;
            bot.enabled = true;
            bot.base_url = format!("http://{}", listener.local_addr().unwrap());
            bot.app_id = "read-receipt".into();
            bot.app_secret = "test".into();
            bot.open_id = "owner".into();
        }
        let can_exit = || idle_exit_due(&state, Duration::ZERO);
        for source in ["ios:test", "feishu"] {
            state.active.store(1, Ordering::SeqCst);
            assert_eq!(
                state
                    .interject
                    .append("session", "queued", vec![], Some(source)),
                1
            );
            let (hook, daemon) = tokio::io::duplex(4096);
            let mut writer: super::Writer = Box::new(daemon);
            assert!(super::answer_interject_poll(
                &state,
                &mut writer,
                AgentKind::Claude,
                "session",
                false,
                &super::HookConsumeMeta::from_poll(AgentKind::Claude, None, "session", false, None),
            )
            .await
            .is_none());
            drop(writer);
            state.finish_activity();
            // On this current-thread runtime the receipt task has not been polled yet.
            assert_eq!(can_exit(), source != "feishu", "{source} after hook exit");
            assert_eq!(state.interject.pending_count("session"), 0);
            let mut reader = tokio::io::BufReader::new(hook);
            assert!(matches!(
                read_msg(&mut reader).await.unwrap(),
                Some(ServerMsg::InterjectDecision {
                    action: InterjectAction::Message, text, ..
                }) if text == "queued"
            ));
        }

        // Answer authentication first, then inspect the actual message before replying.
        let serve = async {
            for (path, response) in [
                (
                    "/open-apis/auth/v3/tenant_access_token/internal",
                    r#"{"code":0,"tenant_access_token":"token"}"#,
                ),
                (
                    "/open-apis/im/v1/messages",
                    r#"{"code":0,"data":{"message_id":"read"}}"#,
                ),
            ] {
                let (socket, _) = listener.accept().await.unwrap();
                let service = service_fn(|request: Request<Incoming>| async move {
                    assert_eq!(request.uri().path(), path);
                    let bytes = request.into_body().collect().await.unwrap().to_bytes();
                    if path == "/open-apis/im/v1/messages" {
                        let body: Value = serde_json::from_slice(&bytes).unwrap();
                        let content: Value =
                            serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
                        assert_eq!(body["msg_type"], "text");
                        assert_eq!(
                            content["text"],
                            crate::i18n::tr(Lang::current(), "autoChannel.msgReadReceipt")
                                .replace("{id}", "0")
                        );
                    }
                    assert!(!can_exit(), "waiting for {path}");
                    Ok::<_, Infallible>(Response::new(Full::new(bytes::Bytes::from_static(
                        response.as_bytes(),
                    ))))
                });
                hyper::server::conn::http1::Builder::new()
                    .keep_alive(false)
                    .serve_connection(TokioIo::new(socket), service)
                    .await
                    .unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(30), serve)
            .await
            .expect("missing Feishu read receipt");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_commands_prevent_idle_exit_only_while_their_replies_are_in_flight() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        {
            let mut config = state.config.lock().unwrap();
            config.channels.auto_activation = false;
            let bot = &mut config.channels.feishu;
            bot.enabled = true;
            bot.base_url = format!("http://{}", listener.local_addr().unwrap());
            bot.app_id = "idle-exit".into();
            bot.app_secret = "test".into();
            bot.open_id = "owner".into();
        }
        // A missing event ID forces a refusal receipt before any on-disk claim or submission.
        let event = serde_json::json!({
            "sender": {"sender_id": {"open_id": "owner"}},
            "message": {"chat_type": "p2p", "message_type": "text"}
        });
        let _listening = state.inbound_listeners.claim("feishu").unwrap();
        // Even a zero timeout must wait for work to finish. An idle listener is not work.
        let can_exit = || idle_exit_due(&state, Duration::ZERO);
        assert!(can_exit());
        for (command, protected) in [
            ("/msg 7", false),
            ("/msg hello", false),
            ("/status", true),
            ("/status 7", true),
            ("/msg 7 hello", true),
        ] {
            let mut request = Box::pin(super::handle_inbound(
                &state,
                "feishu",
                Some(command),
                &event,
            ));
            let (socket, _) = tokio::select! {
                result = listener.accept() => result.unwrap(),
                _ = &mut request => panic!("{command} did not attempt a reply"),
            };
            assert_eq!(can_exit(), !protected, "{command} awaiting Feishu");
            if command == "/status" {
                drop(request);
            } else {
                drop(socket);
                request.await;
            }
            assert!(can_exit(), "{command} cancelled or failed");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_numbered_cursor_hook_holds_idle_exit_through_the_feishu_reply() {
        use crate::development::testkit;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        // A valid numbered command claims its message ID in the instance state directory.
        let _env = testkit::process_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _target = testkit::pin_isolated_target(dir.path());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let state = super::test_state(dir.path());
                state.active.store(0, Ordering::SeqCst);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                {
                    let mut config = state.config.lock().unwrap();
                    config.channels.auto_activation = false;
                    let bot = &mut config.channels.feishu;
                    bot.enabled = true;
                    bot.base_url = format!("http://{}", listener.local_addr().unwrap());
                    bot.app_id = "queued-reply".into();
                    bot.app_secret = "test".into();
                    bot.open_id = "owner".into();
                }
                let _listening = state.inbound_listeners.claim("feishu").unwrap();
                let sid = "working-cursor";
                assert!(state
                    .agents
                    .upsert_working(AgentKind::Cursor, sid, None, None));
                let seq = state.agents.snapshot()[0]["seq"].as_u64().unwrap();
                let command = format!("/msg {seq} review this");
                let event = serde_json::json!({
                    "sender": {"sender_id": {"open_id": "owner"}},
                    "message": {"chat_type": "p2p", "message_type": "text", "message_id": "queued"}
                });
                let mut request = Box::pin(super::handle_inbound(
                    &state,
                    "feishu",
                    Some(&command),
                    &event,
                ));
                let (_socket, _) = tokio::select! {
                    result = listener.accept() => result.unwrap(),
                    _ = &mut request => panic!("missing Feishu queue acknowledgement"),
                };

                // A working Cursor always queues synchronously. Let its turn end while
                // Feishu is still waiting so only the command guard prevents idle exit.
                assert_eq!(state.interject.queued_text(sid), "review this");
                assert!(state.agents.force_idle(sid));
                assert!(!idle_exit_due(&state, Duration::ZERO));
                drop(request);
                assert!(idle_exit_due(&state, Duration::ZERO));
            });
    }

    const ROOT_SESSION: &str = "00000000-0000-4000-8000-000000000001";

    fn enqueue_audited_message(state: &super::ServerState, kind: AgentKind, text: &str) {
        use crate::agents::messenger::{MessageRequest, Sender};
        state.agents.upsert_working(kind, ROOT_SESSION, None, None);
        let mut request =
            MessageRequest::new(kind, ROOT_SESSION, Sender::human("test"), text, vec![]);
        request.operation_id = "op-1".into();
        state.interject.enqueue(&request).unwrap();
        let entry = serde_json::from_value(serde_json::json!({
            "id":request.operation_id,"at":1,"fromLabel":"test","toKind":kind.as_str(),
            "toSessionId":ROOT_SESSION,"action":"send","summary":"review this",
            "outcome":"accepted","transport":"losslessHook"
        }))
        .unwrap();
        state.collab_audit.append(entry).unwrap();
    }

    async fn send_agent_event(
        state: &Arc<super::ServerState>,
        event: serde_json::Value,
    ) -> Option<crate::ipc::InterjectAction> {
        use crate::ipc::{ClientMsg, ServerMsg};
        use tokio::io::{AsyncWriteExt, BufReader};
        let (mut hook, daemon) = tokio::io::duplex(64 * 1024);
        let (read, write) = tokio::io::split(daemon);
        let mut reader: super::Reader = Box::new(BufReader::new(read));
        let mut writer: super::Writer = Box::new(write);
        let event: ClientMsg = serde_json::from_value(event).unwrap();
        crate::ipc::write_msg(&mut hook, &event).await.unwrap();
        hook.shutdown().await.unwrap();
        assert!(matches!(
            super::control_loop(&mut reader, &mut writer, state).await,
            super::Control::Closed
        ));
        drop((reader, writer));
        let mut replies = BufReader::new(hook);
        let decision = match crate::ipc::read_msg(&mut replies).await.unwrap() {
            Some(ServerMsg::InterjectDecision { action, .. }) => Some(action),
            None => None,
            _ => panic!("expected interject decision"),
        };
        assert!(
            crate::ipc::read_msg::<_, ServerMsg>(&mut replies)
                .await
                .unwrap()
                .is_none(),
            "duplicate hook response"
        );
        decision
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn terminal_exit_keeps_unread_numbered_text_for_the_same_loaded_cli() {
        use crate::agents::interject::InterjectStore;
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Codex, "ordinary");
        let queue = &state.interject;
        queue.reserve_feishu_append()(ROOT_SESSION, "first", "owner", "op-2").unwrap();
        for event in ["turn-end", "session-end"] {
            let action = send_agent_event(
                &state,
                serde_json::json!({
                    "type":"agentEvent","agent":"codex","event":event,"session_id":ROOT_SESSION
                }),
            )
            .await;
            assert!(action.is_none());
        }
        // SessionEnd retires the terminal. The same thread can still be loaded.
        assert_eq!(queue.queued_text(ROOT_SESSION), "first");
        assert!(queue.reserve_idle_feishu(ROOT_SESSION, "other").is_err());
        let pending = queue.reserve_idle_feishu(ROOT_SESSION, "owner").unwrap();
        let earlier = pending.batch().expect("lost unread input on terminal exit");
        assert_eq!(
            InterjectStore::merge_text(earlier, "second"),
            "first\n\nsecond"
        );
        pending.checkpoint().unwrap();
        drop(pending);
        assert_eq!(queue.pending_count(ROOT_SESSION), 0);
    }

    #[tokio::test]
    async fn daemon_interject_poll_ignores_subagent_observation_and_leaves_queue_intact() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Codex, "review this");
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
                "interject_poll":true,"observation":{"subagent":true}
            }),
        )
        .await;
        assert_eq!(action, Some(crate::ipc::InterjectAction::None));
        assert_eq!(state.interject.pending_count(ROOT_SESSION), 1);
    }

    #[tokio::test]
    async fn daemon_blocks_unflagged_v7_codex_subagent_poll_and_session_end() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Codex, "review this");
        let child = dir
            .path()
            .join("rollout-2026-12-26T10-00-00-00000000-0000-4000-8000-000000000002.jsonl");
        for (event, poll) in [("activity", true), ("session-end", false)] {
            let action = send_agent_event(
                &state,
                serde_json::json!({
                    "type":"agentEvent","agent":"codex","event":event,"session_id":ROOT_SESSION,
                    "interject_poll":poll,"transcript_path":child
                }),
            )
            .await;
            assert_eq!(action, poll.then_some(crate::ipc::InterjectAction::None));
            assert!(state.agents.session_working(AgentKind::Codex, ROOT_SESSION));
            assert_eq!(state.interject.pending_count(ROOT_SESSION), 1);
        }
    }

    fn assert_consumption(state: &super::ServerState, kind: AgentKind, hook: Option<&str>) {
        use crate::agents::collab::ActivityKind;
        let recent = state.activity_timeline.recent(kind, ROOT_SESSION, 20);
        let consumed: Vec<_> = recent
            .iter()
            .filter(|entry| entry.kind == ActivityKind::Message && entry.name == "consumed")
            .collect();
        let rows = state.collab_audit.query(Some(ROOT_SESSION), 10).unwrap();
        let row = rows.iter().find(|row| row.id == "op-1").unwrap();
        assert_eq!(row.consumed_hook_event.as_deref(), hook);
        if let Some(hook) = hook {
            assert_eq!(consumed.len(), 1, "{recent:?}");
            assert!(consumed[0].brief.contains(hook));
            assert!(consumed[0].brief.contains(ROOT_SESSION));
            assert_eq!(row.consumed_at, Some(consumed[0].at));
            assert_eq!(row.consumed_thread_id.as_deref(), Some(ROOT_SESSION));
        } else {
            assert!(consumed.is_empty(), "{recent:?}");
            assert_eq!(row.consumed_at, None);
            assert_eq!(row.consumed_thread_id, None);
        }
    }

    #[tokio::test]
    async fn lossless_hook_consumption_records_timeline_and_backfills_audit() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Codex, "review this");
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
                "interject_poll":true,
                "observation":{"hookEventName":"PostToolUse","consumerThreadId":ROOT_SESSION}
            }),
        )
        .await;
        assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
        assert_consumption(&state, AgentKind::Codex, Some("PostToolUse"));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_anonymous_codex_completion_cannot_overrule_confirmed_idle() {
        use crate::agents::codex_cli::ThreadState;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Codex, ROOT_SESSION, None, None);
        let check = state.agents.begin_codex_check(ROOT_SESSION).unwrap();
        assert!(state.agents.record_codex_check(
            ROOT_SESSION,
            check,
            ThreadState::Idle,
            Some("finished")
        ));
        state
            .interject
            .append_feishu(ROOT_SESSION, "keep queued", "owner");
        for completion in [
            json!({"tool":{"phase":"post","name":"Read"}}),
            json!({"observation":{"hookEventName":"PostToolUse"}}),
            json!({"stop_drain":true}),
        ] {
            let mut event = json!({
                "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
                "interject_poll":true
            });
            event
                .as_object_mut()
                .unwrap()
                .extend(completion.as_object().unwrap().clone());
            assert_eq!(
                send_agent_event(&state, event).await,
                Some(crate::ipc::InterjectAction::None)
            );
            assert_eq!(state.interject.pending_count(ROOT_SESSION), 1);
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            assert_eq!(
                state.agents.with_codex_work(ROOT_SESSION, || ()),
                Err(ThreadState::Idle)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn only_the_current_root_stop_can_drain_numbered_and_audited_input() {
        use crate::agents::{result::observation, LifecycleEvent};
        use crate::ipc::InterjectAction;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Codex, "review this");
        let start = observation(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            Some(&json!({"turn_id": "current"})),
        );
        assert!(
            state
                .agents
                .apply_observed(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    ROOT_SESSION,
                    None,
                    None,
                    0,
                    Some(&start),
                )
                .accepted
        );
        state
            .interject
            .append_feishu(ROOT_SESSION, "numbered", "owner");
        let child = "00000000-0000-4000-8000-000000000002";
        for (turn, consumer, action, consumed) in [
            ("previous", ROOT_SESSION, InterjectAction::None, false),
            ("current", child, InterjectAction::None, false),
            ("current", ROOT_SESSION, InterjectAction::Message, true),
            ("current", ROOT_SESSION, InterjectAction::None, true),
        ] {
            let actual = send_agent_event(
                &state,
                json!({
                    "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
                    "interject_poll":true,"stop_drain":true,
                    "observation":{"turnId":turn,"consumerThreadId":consumer}
                }),
            ).await;
            assert_eq!(actual, Some(action));
            assert_eq!(
                state.interject.pending_count(ROOT_SESSION),
                if consumed { 0 } else { 2 }
            );
            assert_eq!(
                state.interject_receipt_trace.lock().unwrap().len(),
                usize::from(consumed)
            );
            assert_consumption(&state, AgentKind::Codex, consumed.then_some("Stop"));
        }
    }

    #[tokio::test]
    async fn grok_split_records_consumption_only_after_the_final_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let text = "x".repeat(crate::prompts::GROK_HOOK_CONTEXT_CHARS + 1);
        enqueue_audited_message(&state, AgentKind::Grok, &text);
        for pending in [1, 0] {
            let action = send_agent_event(
                &state,
                serde_json::json!({
                    "type":"agentEvent","agent":"grok","event":"activity","session_id":ROOT_SESSION,
                    "interject_poll":true,"observation":{"hookEventName":"PostToolUse"}
                }),
            )
            .await;
            assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
            assert_eq!(state.interject.pending_count(ROOT_SESSION), pending);
            assert_consumption(
                &state,
                AgentKind::Grok,
                (pending == 0).then_some("PostToolUse"),
            );
        }
    }

    #[tokio::test]
    async fn legacy_antigravity_poll_infers_pre_invocation_hook_name() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Antigravity, "review this");
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"antigravity","event":"turn-start",
                "session_id":ROOT_SESSION,"interject_poll":true
            }),
        )
        .await;
        assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
        assert_consumption(&state, AgentKind::Antigravity, Some("PreInvocation"));
    }

    #[tokio::test]
    async fn a_delivered_answer_records_the_timeline_and_backfills_audit() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        enqueue_audited_message(&state, AgentKind::Claude, "review this");
        let mut task = interject_task(false);
        task.agent_session_id = Some(ROOT_SESSION.into());
        let source = super::SessionInterjections::for_task(&state, &task, None).unwrap();
        let guard = Arc::new(());
        let (id, _) = source
            .snapshot(Arc::downgrade(&guard), None)
            .entries
            .pop()
            .unwrap();
        assert_consumption(&state, AgentKind::Claude, None);
        source.remove_delivered(&[id]);
        assert_consumption(&state, AgentKind::Claude, Some("AskHumanAnswer"));
    }

    #[tokio::test]
    async fn codex_stop_drains_a_desktop_send_and_leaves_an_unmute_notice_for_tools() {
        use crate::agents::messenger::{MessageRequest, Sender};
        use crate::ipc::{ClientMsg, InterjectAction, ServerMsg};
        use tokio::io::{AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Codex, "session", None, None);
        let notice = MessageRequest::new(
            AgentKind::Codex,
            "session",
            Sender::SystemNotice {
                code: "unmute".into(),
            },
            "unmuted",
            vec![],
        );
        state.interject.enqueue(&notice).unwrap();
        let result = super::agent_control::desktop_operation(
            &state,
            crate::codex_desktop::Operation::Send {
                id: uuid::Uuid::new_v4().to_string(),
                session_id: "session".into(),
                text: "review this".into(),
                files: vec![],
            },
        )
        .await
        .unwrap();
        assert_eq!(result["delivery"]["tier"], "losslessHook");
        for (stop, action, expected) in [
            (true, InterjectAction::Message, "review this"),
            (true, InterjectAction::None, ""),
            (false, InterjectAction::Message, "unmuted"),
        ] {
            let (mut hook, daemon) = tokio::io::duplex(8192);
            let (read, write) = tokio::io::split(daemon);
            let mut reader: super::Reader = Box::new(BufReader::new(read));
            let mut writer: super::Writer = Box::new(write);
            let event: ClientMsg = serde_json::from_value(serde_json::json!({
                "type":"agentEvent","agent":"codex","event":"activity","session_id":"session",
                "interject_poll":true,"stop_drain":stop,
            }))
            .unwrap();
            crate::ipc::write_msg(&mut hook, &event).await.unwrap();
            hook.shutdown().await.unwrap();
            assert!(matches!(
                super::control_loop(&mut reader, &mut writer, &state).await,
                super::Control::Closed
            ));
            drop(writer);
            let Some(ServerMsg::InterjectDecision {
                action: actual,
                text,
                ..
            }) = crate::ipc::read_msg(&mut BufReader::new(hook))
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!((actual, text.as_str()), (action, expected));
        }
        assert_eq!(state.interject.pending_count("session"), 0);
    }

    #[tokio::test]
    async fn an_answer_claim_excludes_only_its_own_messages_from_hook_polls() {
        use crate::agents::interject::PollOutcome;
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "session", None, None);
        let source =
            super::SessionInterjections::for_task(&state, &interject_task(false), None).unwrap();
        state.interject.append("session", "first", vec![], None);
        let guard = Arc::new(());
        let (id, entry) = source
            .snapshot(Arc::downgrade(&guard), None)
            .entries
            .pop()
            .unwrap();
        assert_eq!(entry.message, "first");
        assert!(matches!(state.interject.poll("session"), PollOutcome::None));
        state.interject.append("session", "second", vec![], None);
        assert_eq!(
            super::subs::agents_snapshot_for_gui(&state)[0]["pendingInterjectCount"],
            1
        );
        let PollOutcome::Message { delivery, .. } = state.interject.poll("session") else {
            panic!()
        };
        assert_eq!(delivery.text, "second");
        source.remove_delivered(&[id]);
        assert_eq!(state.interject.pending_count("session"), 0);
    }

    #[test]
    fn recoverable_asks_and_whats_next_deliver_interjections_and_receipts() {
        use crate::daemon::recovery::Outcome;

        async fn check(whats_next: bool) {
            let dir = tempfile::tempdir().unwrap();
            let state = super::test_state(dir.path());
            state
                .agents
                .upsert_working(AgentKind::Claude, "session", None, None);
            state
                .interject
                .append("session", "queued text", Vec::new(), Some("ios:test"));
            state.interject.persist();
            assert_eq!(
                super::subs::agents_snapshot_for_gui(&state)[0]["pendingInterject"],
                true
            );
            let (tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
            state.agent_subs.lock().unwrap().push(tx);

            let task = interject_task(whats_next);
            let context = interject_recovery(dir.path(), &task);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.try_submit(interject_answer()));
            let saved = context
                .store
                .request(&context.id)
                .unwrap()
                .unwrap()
                .decision
                .unwrap();
            assert_eq!(
                saved["answer"]["interjections"][0]["message"],
                "queued text"
            );
            assert_eq!(saved["interjection_ids"].as_array().unwrap().len(), 1);
            assert_eq!(saved["numbered_interjection_ids"], serde_json::json!([]));
            let rendered = rx.recv().await.unwrap();
            assert_eq!(rendered.stdout, "[user_interjection]\nqueued text");
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            context.finish(&Outcome::Ask(rendered)).unwrap();
            assert_eq!(
                super::completed_interjections(&context.store, &context.id).unwrap(),
                [saved["interjection_ids"][0].as_str().unwrap()]
            );
            assert_eq!(state.interject.pending_count("session"), 0);
            let restored = super::test_state(dir.path());
            assert_eq!(restored.interject.pending_count("session"), 0);
            let super::ServerMsg::AgentsState { agents, .. } = updates.try_recv().unwrap() else {
                panic!("expected an agent snapshot");
            };
            assert_eq!(agents[0]["pendingInterject"], false);
            assert_eq!(agents[0]["pendingInterjectCount"], 0);
            assert_eq!(
                *state.interject_receipt_trace.lock().unwrap(),
                vec![("session".to_string(), vec!["ios:test".to_string()])]
            );
        }

        // The initial snapshot and the async finalizer both filter sessions by the Dev target.
        let _env = crate::development::testkit::process_env_lock();
        for whats_next in [false, true] {
            super::block_on(check(whats_next));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn other_and_unidentified_answers_cannot_take_retained_codex_input() {
        for kind in [Some("claude"), None] {
            let dir = tempfile::tempdir().unwrap();
            let state = super::test_state(dir.path());
            state
                .interject
                .append_feishu("session", "numbered", "owner");
            state.interject.persist();
            drop(state);
            let state = super::test_state(dir.path());
            state
                .agents
                .upsert_working(AgentKind::Claude, "session", None, None);
            let mut task = interject_task(false);
            task.agent_kind = kind.map(str::to_owned);
            let context = interject_recovery(dir.path(), &task);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.try_submit(interject_answer()));
            let answer = rx.recv().await.unwrap();
            assert!(!answer.stdout.contains("numbered"));
            context
                .finish(&crate::daemon::recovery::Outcome::Ask(answer))
                .unwrap();
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            assert_eq!(state.interject.pending_count("session"), 1);
            drop((coordinator, state));
            let restored = super::test_state(dir.path());
            let input = restored
                .interject
                .take_idle_feishu("session", "owner")
                .unwrap()
                .unwrap();
            assert_eq!(input.text, "numbered");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_accepted_answer_and_a_hook_cannot_both_deliver_feishu_text() {
        use crate::agents::interject::PollOutcome;
        for whats_next in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = super::test_state(dir.path());
            let mut task = interject_task(whats_next);
            task.agent_kind = Some("codex".into());
            let context = interject_recovery(dir.path(), &task);
            let (coordinator, mut answer) =
                interject_coordinator(&state, &task, Some(context.clone()));
            let queue = &state.interject;
            let active = Arc::new(());
            assert!(matches!(
                queue.poll_for_turn("session", Arc::downgrade(&active), false),
                PollOutcome::None
            ));
            queue.append_feishu("session", "queued text", "owner");
            assert!(coordinator.try_submit(interject_answer()));

            // On this current-thread runtime the accepted answer owns its claim
            // before the renderer runs. Neither a tool nor Stop may take it.
            for stop_drain in [false, true] {
                assert!(matches!(
                    queue.poll_for_turn("session", Arc::downgrade(&active), stop_drain),
                    PollOutcome::None
                ));
            }
            assert!(queue.take_idle_feishu("session", "owner").is_err());
            let rendered = answer.recv().await.unwrap();
            assert_eq!(rendered.stdout, "[user_interjection]\nqueued text");
            assert!(matches!(queue.poll_codex("session"), PollOutcome::None));
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            context
                .finish(&crate::daemon::recovery::Outcome::Ask(rendered))
                .unwrap();
            assert_eq!(queue.pending_count("session"), 0);
            assert!(queue
                .take_idle_feishu("session", "owner")
                .unwrap()
                .is_none());
        }
    }

    #[tokio::test]
    async fn a_rejected_decision_releases_its_interjections_to_the_hook() {
        use crate::agents::interject::PollOutcome;

        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let task = interject_task(false);
        let context = interject_recovery(dir.path(), &task);
        assert!(context
            .store
            .decide(&context.id, &serde_json::json!({}))
            .unwrap());
        let (coordinator, _answer) = interject_coordinator(&state, &task, Some(context));
        state
            .interject
            .append("session", "follow up", Vec::new(), None);
        assert!(!coordinator.try_submit(interject_answer()));
        assert!(matches!(
            state.interject.poll("session"),
            PollOutcome::Message { delivery, .. } if delivery.text == "follow up"
        ));
    }

    #[tokio::test]
    async fn agent_note_interjection_stays_queued_for_ask_user_question() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .interject
            .append("session", "follow up", Vec::new(), None);
        let mut task = interject_task(false);
        let ordinary = super::ask_dedup::coalesce_fingerprint(&task);
        for takeover in [true, false] {
            task.ask_user_question = takeover;
            assert_eq!(
                super::ask_dedup::coalesce_fingerprint(&task) == ordinary,
                !takeover
            );
            let context = interject_recovery(dir.path(), &task);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context));
            assert!(coordinator.try_submit(interject_answer()));
            assert_eq!(
                rx.recv().await.unwrap().stdout.contains("follow up"),
                !takeover
            );
            assert_eq!(
                state.interject.pending_count("session"),
                usize::from(takeover)
            );
        }
    }

    #[tokio::test]
    async fn with_notes_off_an_answer_does_not_carry_queued_messages() {
        // docs/specs/agent-notes.md D24: off is the behavior from before answers carried them.
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .interject
            .append("session", "queued text", Vec::new(), None);
        assert!(
            super::SessionInterjections::for_task(&state, &interject_task(false), None).is_some()
        );

        state.config.lock().unwrap().experimental.agent_notes = false;
        for whats_next in [false, true] {
            let task = interject_task(whats_next);
            assert!(super::SessionInterjections::for_task(&state, &task, None).is_none());
            let context = interject_recovery(dir.path(), &task);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.try_submit(interject_answer()));
            let stdout = rx.recv().await.unwrap().stdout;
            assert!(!stdout.contains("[user_interjection]"), "{stdout}");
            assert!(!stdout.contains("queued text"), "{stdout}");
            // Still queued, for the hook that delivers it at the Agent's next tool call.
            assert_eq!(state.interject.pending_count("session"), 1);
            let saved = context
                .store
                .request(&context.id)
                .unwrap()
                .unwrap()
                .decision
                .unwrap();
            assert!(saved["answer"].get("interjections").is_none());
        }
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stopped_native_legacy_and_cancelled_requests_do_not_consume_interjections() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .interject
            .append("session", "queued text", Vec::new(), None);
        let entries = state.interject.snapshot("session");
        for excluded in ["stop", "native", "legacy", "cancel"] {
            let mut task = interject_task(false);
            task.stop_confirmation = excluded == "stop";
            task.native_request_id = (excluded == "native").then(|| "native".into());
            let recovery = (excluded != "legacy").then(|| interject_recovery(dir.path(), &task));
            let (coordinator, mut rx) = interject_coordinator(&state, &task, recovery.clone());
            let answer = if excluded == "cancel" {
                crate::models::ChannelResult::cancel("popup")
            } else {
                interject_answer()
            };
            assert!(coordinator.try_submit(answer));
            assert!(!rx
                .recv()
                .await
                .unwrap()
                .stdout
                .contains("[user_interjection]"));
            assert_eq!(state.interject.snapshot("session"), entries);
            if let Some(context) = recovery {
                let saved = context
                    .store
                    .request(&context.id)
                    .unwrap()
                    .unwrap()
                    .decision
                    .unwrap();
                assert!(saved["answer"].get("interjections").is_none());
            }
        }
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
    }

    fn save_answer_with_interjections(
        state: &super::ServerState,
        context: &crate::daemon::recovery::RequestContext,
    ) {
        let batch = state.interject.reserve_answer(
            "session",
            crate::agents::interject::QueueScope::Codex,
            std::sync::Weak::new(),
            None,
        );
        let (ids, interjections): (Vec<_>, Vec<_>) = batch.entries.into_iter().unzip();
        let answer = crate::models::ChannelResult {
            interjections,
            ..interject_answer()
        };
        // Ordinary fixtures exercise decisions written before numbered input existed.
        let mut decision = serde_json::json!({
            "answer": answer,
            "directive": null,
            "interjection_ids": ids,
        });
        if !batch.numbered_ids.is_empty() {
            decision["numbered_interjection_ids"] = serde_json::json!(batch.numbered_ids);
        }
        assert!(context.store.decide(&context.id, &decision).unwrap());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn restored_answer_cannot_repeat_a_hook_read_or_pick_up_an_identical_append() {
        use crate::daemon::recovery::Outcome;
        use crate::ipc::{read_msg, InterjectAction, ServerMsg};

        let dir = tempfile::tempdir().unwrap();
        let mut task = interject_task(false);
        task.agent_kind = Some("codex".into());
        let context = interject_recovery(dir.path(), &task);
        let state = super::test_state(dir.path());
        state.interject.append_feishu("session", "same", "owner");
        state.interject.persist();
        save_answer_with_interjections(&state, &context);
        drop(state);

        // The daemon serves tools while the old Ask is still attaching its IM channels.
        let state = super::test_state(dir.path());
        let (hook, daemon) = tokio::io::duplex(4096);
        let mut writer: super::Writer = Box::new(daemon);
        let batch =
            super::take_with_receipts(&state, "session", || state.interject.poll_codex("session"));
        assert!(super::answer_interject_batch(
            &state,
            &mut writer,
            AgentKind::Codex,
            "session",
            &super::HookConsumeMeta::from_poll(AgentKind::Codex, None, "session", false, None),
            batch,
            None,
        )
        .await
        .is_none());
        let mut reader = tokio::io::BufReader::new(hook);
        assert!(matches!(
            read_msg(&mut reader).await.unwrap(),
            Some(ServerMsg::InterjectDecision {
                action: InterjectAction::Message, text, ..
            }) if text == "same"
        ));
        state.interject.append_feishu("session", "same", "other");
        state.interject.persist();
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.restore_answer().unwrap());
        let answer = rx.recv().await.unwrap();
        assert!(!answer.stdout.contains("same"));
        context.finish(&Outcome::Ask(answer)).unwrap();
        assert!(super::completed_interjections(&context.store, &context.id)
            .unwrap()
            .is_empty());
        assert_eq!(state.interject_receipt_trace.lock().unwrap().len(), 1);
        assert!(state
            .interject
            .take_idle_feishu("session", "owner")
            .is_err());
        let pending = state
            .interject
            .take_idle_feishu("session", "other")
            .unwrap()
            .unwrap();
        assert_eq!(pending.text, "same");
    }

    #[tokio::test]
    async fn restored_answer_preserves_ordinary_text_and_legacy_attachments_after_cleanup() {
        use crate::agents::interject::PollOutcome;
        use crate::daemon::recovery::{Outcome, RequestContext};

        for (legacy, hook_first) in [(true, false), (false, false), (false, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut task = interject_task(false);
            task.agent_kind = Some("codex".into());
            let context = interject_recovery(dir.path(), &task);
            let state = super::test_state(dir.path());
            let attachment = crate::models::FileAttachment {
                path: "/tmp/example.txt".into(),
                name: "example.txt".into(),
                size: 8,
                is_image: false,
            };
            state
                .interject
                .append("session", "attached", vec![attachment], None);
            state.interject.append("session", "ordinary", vec![], None);
            if legacy {
                save_answer_with_interjections(&state, &context);
                assert!(state.interject.clear("session"));
                state.interject.persist();
            } else {
                let (coordinator, mut rx) =
                    interject_coordinator(&state, &task, Some(context.clone()));
                assert!(coordinator.try_submit(interject_answer()));
                assert!(rx.recv().await.unwrap().stdout.contains("ordinary"));
                // Simulate an interruption before the terminal transaction.
                assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            }
            let store = context.store.clone();
            let id = context.id.clone();
            drop(context);
            drop(state);
            let state = super::test_state(dir.path());
            assert_eq!(
                state.interject.pending_count("session"),
                if legacy { 0 } else { 2 }
            );
            if hook_first {
                // Hooks can finish while the recovered request is attaching its channels.
                let PollOutcome::Message { delivery, .. } = state.interject.poll("session") else {
                    panic!("expected an ordinary hook delivery");
                };
                assert!(delivery.text.contains("ordinary"));
                assert_eq!(delivery.attachments[0].path, "/tmp/example.txt");
                drop(delivery);
                state.interject.persist();
                state.interject.append("session", "ordinary", vec![], None);
            }
            let context = RequestContext::new(store, id, true);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.restore_answer().unwrap());
            let answer = rx.recv().await.unwrap();
            context.finish(&Outcome::Ask(answer)).unwrap();
            let saved = context.store.request(&context.id).unwrap().unwrap();
            let Some(Outcome::Ask(answer)) = saved.outcome else {
                panic!("missing terminal answer");
            };
            assert_eq!(answer.stdout.contains("/tmp/example.txt"), !hook_first);
            assert_eq!(answer.stdout.contains("ordinary"), !hook_first);
            let restarted = super::test_state(dir.path());
            assert_eq!(
                restarted.interject.pending_count("session"),
                usize::from(hook_first)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_final_answer_transaction_rechecks_its_receivers_after_rendering() {
        use crate::daemon::recovery::{Call, Outcome};
        use crate::models::{OutputFormat, QuestionAnswer};

        for (handoff, format, follower) in [
            (true, OutputFormat::Text, false),
            (false, OutputFormat::Text, false),
            (false, OutputFormat::Json, false),
            (false, OutputFormat::Json, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut task = interject_task(handoff);
            task.agent_kind = Some("codex".into());
            task.output_format = format;
            let call = Call::new();
            let context = interject_recovery_with_call(dir.path(), &task, &call);
            if follower {
                context
                    .store
                    .attach(&context.id, &Call::new(), "test")
                    .unwrap();
            }
            let state = super::test_state(dir.path());
            state
                .interject
                .append_feishu("session", "numbered instruction", "owner");
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            let mut result = interject_answer();
            result.answers.push(QuestionAnswer {
                user_input: Some("original reply".into()),
                ..Default::default()
            });
            assert!(coordinator.try_submit(result));
            let answer = rx.recv().await.unwrap();
            assert!(answer.stdout.contains("numbered instruction"));
            context.store.cancel_absent_call(&call.id).unwrap();
            assert_eq!(
                context.store.active_calls(&context.id).unwrap(),
                u64::from(follower)
            );
            let Outcome::Ask(sent) = context.finish(&Outcome::Ask(answer)).unwrap() else {
                panic!("a decision remains an answer when the caller exits");
            };
            assert!(sent.stdout.contains("original reply"));
            assert_eq!(sent.stdout.contains("numbered instruction"), follower);
            let saved = context.store.request(&context.id).unwrap().unwrap();
            assert!(
                matches!(saved.outcome, Some(Outcome::Ask(answer)) if answer.stdout == sent.stdout)
            );
            assert_eq!(
                super::completed_interjections(&context.store, &context.id)
                    .unwrap()
                    .len(),
                usize::from(follower)
            );
            assert_eq!(
                state.interject.pending_count("session"),
                usize::from(!follower)
            );
            if !follower {
                assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
                let restored = crate::agents::interject::InterjectStore::load_from(
                    &dir.path().join("interject.json"),
                );
                assert_eq!(restored.queued_text("session"), "numbered instruction");
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn restored_answer_needs_a_waiter_and_spends_only_one_warned_recovery() {
        use crate::daemon::recovery::{Call, Outcome, RequestContext};

        for (waiter, interrupted_again) in [(false, false), (true, false), (true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut task = interject_task(true);
            task.agent_kind = Some("codex".into());
            let call = Call::new();
            let context = interject_recovery_with_call(dir.path(), &task, &call);
            if waiter {
                context
                    .store
                    .attach(&context.id, &Call::new(), "test")
                    .unwrap();
            }
            let state = super::test_state(dir.path());
            state.interject.append_feishu("session", "first", "owner");
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.try_submit(interject_answer()));
            state.interject.append_feishu("session", "later", "owner");
            assert_eq!(
                rx.recv().await.unwrap().stdout,
                "[user_interjection]\nfirst"
            );
            // The caller cannot see the rendered answer until the terminal result is saved.
            assert!(matches!(
                state.interject.poll_codex("session"),
                crate::agents::interject::PollOutcome::None
            ));
            let store = context.store.clone();
            let id = context.id.clone();
            drop((state, context, coordinator));
            store.cancel_absent_call(&call.id).unwrap();
            assert_eq!(store.active_calls(&id).unwrap(), u64::from(waiter));

            let state = super::test_state(dir.path());
            let context = RequestContext::new(store.clone(), id.clone(), true);
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.restore_answer().unwrap());
            let answer = rx.recv().await.unwrap();
            assert_eq!(answer.stdout.contains("first\n[AskHuman recovery]"), waiter);
            assert!(!answer.stdout.contains("later"));
            if !interrupted_again {
                context.finish(&Outcome::Ask(answer)).unwrap();
            }
            // A later entry does not suppress the confirmed read of the
            // first entry. No waiter or no durable result means no receipt.
            let consumed = waiter && !interrupted_again;
            assert_eq!(
                *state.interject_receipt_trace.lock().unwrap(),
                vec![("session".to_owned(), vec!["feishu".to_owned()]); usize::from(consumed)]
            );
            drop((state, context, coordinator));

            let state = super::test_state(dir.path());
            if interrupted_again {
                let context = RequestContext::new(store.clone(), id.clone(), true);
                let (coordinator, mut rx) =
                    interject_coordinator(&state, &task, Some(context.clone()));
                assert!(coordinator.restore_answer().unwrap());
                let answer = rx.recv().await.unwrap();
                assert!(!answer.stdout.contains("first"));
                assert!(!answer.stdout.contains("later"));
                context.finish(&Outcome::Ask(answer)).unwrap();
            }
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            let pending = state.interject.snapshot("session");
            assert_eq!(pending.len(), if waiter { 1 } else { 2 });
            if !waiter {
                assert!(pending[0]
                    .1
                    .message
                    .starts_with("first\n[AskHuman recovery]"));
            }
            assert_eq!(pending.last().unwrap().1.message, "later");
            assert_eq!(
                super::completed_interjections(&store, &id).unwrap().len(),
                usize::from(waiter && !interrupted_again)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn only_the_original_call_recovers_a_consumed_numbered_batch() {
        use crate::daemon::ask_dedup::{fingerprint, session_key, ReplayCache};
        use crate::daemon::recovery::{Call, Outcome, Store};
        use std::time::Instant;

        for (numbered, ordinary) in [(true, false), (true, true), (false, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut task = interject_task(false);
            task.agent_kind = Some("codex".into());
            let call = Call::new();
            let context = interject_recovery_with_call(dir.path(), &task, &call);
            let state = super::test_state(dir.path());
            if numbered {
                state
                    .interject
                    .append_feishu("session", "queued A", "owner");
            }
            if ordinary {
                state.interject.append("session", "queued B", vec![], None);
            }
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            let mut answer = interject_answer();
            answer.answers.push(crate::models::QuestionAnswer {
                user_input: Some("keep this answer".into()),
                ..Default::default()
            });
            assert!(coordinator.submit_attributed_answer(answer, "reviewer".into()));
            let mut full = rx.recv().await.unwrap();
            let append = |stdout: &mut String| stdout.push_str("\n[status]\nguidance");
            append(&mut full.stdout);
            context.update_answer_without_queue(append);
            let Outcome::Ask(original) = context.finish(&Outcome::Ask(full)).unwrap() else {
                panic!("expected the original answer");
            };
            assert_eq!(original.stdout.contains("queued A"), numbered);
            assert_eq!(original.stdout.contains("queued B"), ordinary);
            assert_eq!(context.replay_answer().is_some(), numbered);
            let replay = context.replay_answer().unwrap_or(&original).clone();
            assert!(replay.stdout.contains("keep this answer"));
            assert!(replay.stdout.contains("reviewer"));
            assert!(replay.stdout.contains("guidance"));
            assert!(!replay.stdout.contains("queued A"));
            assert_eq!(replay.stdout.contains("queued B"), !numbered);
            drop((coordinator, context, state));

            let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
            let resumed = store.resume(&call, Some("test")).unwrap().unwrap();
            let Some(Outcome::Ask(reconnected)) = resumed.outcome else {
                panic!("lost the original answer");
            };
            assert_eq!(reconnected.stdout, original.stdout);
            let saved = store.requests().unwrap();
            let now = saved[0].finished_at_ms.unwrap();
            let mut cache = ReplayCache::new();
            for (key, entry) in super::live_update::replay_entries(&saved, now) {
                cache.put(&key, entry);
            }
            let hit = cache
                .get_fresh(
                    &session_key(&task).unwrap(),
                    &fingerprint(&task),
                    Instant::now(),
                )
                .unwrap();
            assert_eq!(hit.outcome.stdout, replay.stdout);
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_withdrawn_numbered_id_does_not_change_ordinary_replay() {
        use crate::daemon::recovery::Outcome;

        let dir = tempfile::tempdir().unwrap();
        let mut task = interject_task(false);
        task.agent_kind = Some("codex".into());
        let context = interject_recovery(dir.path(), &task);
        let state = super::test_state(dir.path());
        state
            .interject
            .append_feishu("session", "withdrawn", "owner");
        state.interject.append("session", "ordinary", vec![], None);
        save_answer_with_interjections(&state, &context);
        assert!(state
            .interject
            .withdraw_numbered_feishu("session", "owner")
            .unwrap());
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.restore_answer().unwrap());
        let answer = rx.recv().await.unwrap();
        assert_eq!(answer.stdout, "[user_interjection]\nordinary");
        context.finish(&Outcome::Ask(answer)).unwrap();
        assert!(context.replay_answer().is_none());
        let saved = context.store.requests().unwrap();
        let now = saved[0].finished_at_ms.unwrap();
        let entries = super::live_update::replay_entries(&saved, now);
        assert_eq!(entries[0].1.outcome.stdout, "[user_interjection]\nordinary");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_committed_mixed_answer_cannot_replay_its_ordinary_companion() {
        use crate::agents::interject::InterjectStore;
        use crate::daemon::recovery::Outcome;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let mut task = interject_task(false);
        task.agent_kind = Some("codex".into());
        let context = interject_recovery(dir.path(), &task);
        let state = super::test_state(dir.path());
        state
            .interject
            .append_feishu("session", "numbered", "owner");
        state.interject.append("session", "ordinary", vec![], None);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.try_submit(interject_answer()));
        state.interject.append("session", "later", vec![], None);
        let answer = rx.recv().await.unwrap();
        assert!(answer.stdout.contains("numbered"));
        assert!(answer.stdout.contains("ordinary"));
        assert!(!answer.stdout.contains("later"));
        state.interject.persist();
        let before_cleanup = std::fs::read(&path).unwrap();
        context.finish(&Outcome::Ask(answer)).unwrap();
        assert_eq!(
            super::completed_interjections(&context.store, &context.id)
                .unwrap()
                .len(),
            2
        );
        drop((coordinator, state));

        // Simulate interruption between committing the result and removing the queue entries.
        std::fs::write(&path, before_cleanup).unwrap();
        let restored = InterjectStore::load_reconciled(&path, |id| {
            super::completed_interjections(&context.store, id)
        });
        assert_eq!(restored.queued_text("session"), "later");
        assert_eq!(
            InterjectStore::load_from(&path).queued_text("session"),
            "later"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_completed_answer_settles_only_its_checkpointed_numbered_input() {
        use crate::agents::interject::InterjectStore;
        use crate::daemon::recovery::{Call, Outcome, Store};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let state = super::test_state(dir.path());
        let mut task = interject_task(false);
        task.agent_kind = Some("codex".into());
        let call = Call::new();
        let context = interject_recovery_with_call(dir.path(), &task, &call);
        state.interject.append_feishu("session", "first", "owner");
        save_answer_with_interjections(&state, &context);
        let owner = Arc::new(());
        let snapshot = state
            .interject
            .snapshot_for_answer("session", Arc::downgrade(&owner));
        let ids = [snapshot[0].0.clone()];
        state.interject.append_feishu("session", "later", "owner");
        state.interject.persist();
        let unread = std::fs::read(&path).unwrap();
        assert!(state.interject.checkpoint_answer(
            "session",
            &Arc::downgrade(&owner),
            &ids,
            &context.id
        ));
        let checkpoint = std::fs::read(&path).unwrap();
        let pins = state.interject.checkpointed_requests();
        assert!(pins.contains(&context.id));
        let request_id = context.id.clone();
        assert!(super::completed_interjections(&context.store, &context.id)
            .unwrap()
            .is_empty());
        drop(owner);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.restore_answer().unwrap());
        let result = rx.recv().await.unwrap();
        assert_eq!(result.stdout, "[user_interjection]\nfirst");
        context.finish(&Outcome::Ask(result)).unwrap();
        context.store.delivered(&call).unwrap();
        drop(coordinator);
        drop(context);
        drop(state);

        // Reconstruct the last durable snapshot when post-render cleanup failed.
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        std::fs::write(&path, checkpoint).unwrap();
        let after_expiry = chrono::Utc::now().timestamp_millis() + 600_000;
        store.prune_except(after_expiry, &pins).unwrap();
        assert!(store.request(&request_id).unwrap().is_some());
        let restored =
            InterjectStore::load_reconciled(&path, |id| super::completed_interjections(&store, id));
        assert!(restored.checkpointed_requests().is_empty());
        assert_eq!(
            InterjectStore::load_from(&path).queued_text("session"),
            "later"
        );
        let batch = restored
            .take_idle_feishu("session", "owner")
            .unwrap()
            .unwrap();
        assert_eq!(batch.text, "later");
        // A decision can exist without a successful handoff. Never clear by decision alone.
        std::fs::write(&path, unread).unwrap();
        let restored =
            InterjectStore::load_reconciled(&path, |id| super::completed_interjections(&store, id));
        assert_eq!(restored.queued_text("session"), "first\n\nlater");
        store
            .prune_except(after_expiry, &restored.checkpointed_requests())
            .unwrap();
        assert!(store.request(&request_id).unwrap().is_none());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn restoring_a_decision_cannot_confirm_input_omitted_after_a_failed_prepare() {
        use crate::agents::interject::InterjectStore;
        use crate::daemon::recovery::{Call, Outcome, Store};

        for whats_next in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("interject.json");
            let original = dir.path().join("last-queue");
            let state = super::test_state(dir.path());
            let mut task = interject_task(whats_next);
            task.agent_kind = Some("codex".into());
            let call = Call::new();
            let context = interject_recovery_with_call(dir.path(), &task, &call);
            state.interject.append_feishu("session", "first", "owner");
            save_answer_with_interjections(&state, &context);
            let guard = Arc::new(());
            let owner = Arc::downgrade(&guard);
            let entries = state
                .interject
                .snapshot_for_answer("session", owner.clone());
            let id = &entries[0].0;
            assert!(state.interject.checkpoint_answer(
                "session",
                &owner,
                std::slice::from_ref(id),
                &context.id,
            ));
            drop(guard);
            drop(state);

            // The second preparation fails, leaving the previous atomic snapshot
            // and the accepted answer intact. The answer itself can still succeed.
            let state = super::test_state(dir.path());
            std::fs::rename(&path, &original).unwrap();
            std::fs::create_dir(&path).unwrap();
            let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
            assert!(coordinator.restore_answer().unwrap());
            let result = rx.recv().await.unwrap();
            assert_eq!(result.exit_code, 0);
            assert!(!result.stdout.contains("first"));
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&original, &path).unwrap();
            context.finish(&Outcome::Ask(result)).unwrap();
            context.store.delivered(&call).unwrap();
            state.interject.append_feishu("session", "later", "owner");
            state.interject.persist();
            drop(coordinator);
            drop(context);
            drop(state);

            let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
            let restarted = InterjectStore::load_reconciled(&path, |request| {
                super::completed_interjections(&store, request)
            });
            let batch = restarted.snapshot("session");
            assert_eq!(batch.len(), 2);
            assert_eq!(&batch[0].0, id);
            assert!(batch[0].1.message.starts_with("first\n[AskHuman recovery]"));
            assert_eq!(batch[1].1.message, "later");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_unwritable_handoff_keeps_numbered_input_out_of_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        let mut task = interject_task(false);
        task.agent_kind = Some("codex".into());
        let context = interject_recovery(dir.path(), &task);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context));
        let path = dir.path().join("interject.json");
        std::fs::create_dir(&path).unwrap();
        state.interject.append_feishu("session", "first", "owner");
        assert!(coordinator.try_submit(interject_answer()));
        let answer = rx.recv().await.unwrap();
        assert!(!answer.stdout.contains("first"));
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
        std::fs::remove_dir(&path).unwrap();
        let batch = state
            .interject
            .take_idle_feishu("session", "owner")
            .unwrap()
            .unwrap();
        assert_eq!(batch.text, "first");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn restoring_an_answer_with_notes_off_does_not_repeat_its_feishu_input() {
        for (whats_next, later) in [(false, false), (true, false), (false, true), (true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut task = interject_task(whats_next);
            task.agent_kind = Some("codex".into());
            let context = interject_recovery(dir.path(), &task);
            let state = super::test_state(dir.path());
            state.interject.append_feishu("session", "first", "owner");
            state.interject.persist();
            save_answer_with_interjections(&state, &context);
            drop(state);

            let restored = super::test_state(dir.path());
            restored.config.lock().unwrap().experimental.agent_notes = false;
            let (coordinator, mut rx) =
                interject_coordinator(&restored, &task, Some(context.clone()));
            assert!(coordinator.restore_answer().unwrap());
            if later {
                restored
                    .interject
                    .append_feishu("session", "later", "owner");
            }
            assert!(restored
                .interject
                .take_idle_feishu("session", "owner")
                .is_err());
            let rendered = rx.recv().await.unwrap();
            assert_eq!(rendered.stdout, "[user_interjection]\nfirst");
            context
                .finish(&crate::daemon::recovery::Outcome::Ask(rendered))
                .unwrap();
            let from_disk = super::test_state(dir.path());
            let pending = from_disk
                .interject
                .take_idle_feishu("session", "owner")
                .unwrap();
            if later {
                let batch = pending.unwrap();
                assert_eq!(batch.text, "later");
                let read = batch.read_receipts(vec!["feishu".into()]);
                assert_eq!(
                    read.feishu_owners,
                    std::collections::HashSet::from(["owner".to_owned()])
                );
                assert_eq!(read.channels, ["feishu"]);
            } else {
                assert!(pending.is_none());
            }
            // Exactly one batch was consumed in either case. A later
            // append remains pending and keeps its own receipt information.
            assert_eq!(
                *restored.interject_receipt_trace.lock().unwrap(),
                vec![("session".to_string(), vec!["feishu".to_string()])]
            );
            assert!(from_disk.interject_receipt_trace.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn replay_after_interjection_decision_save_removes_only_saved_ids() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("interject.json"),
            r#"{"sessions":{"session":["before crash"]}}"#,
        )
        .unwrap();
        let state = super::test_state(dir.path());
        let task = interject_task(false);
        let context = interject_recovery(dir.path(), &task);
        save_answer_with_interjections(&state, &context);
        drop(state);

        let restored = super::test_state(dir.path());
        restored
            .interject
            .append("session", "after restart", Vec::new(), None);
        let (coordinator, mut rx) = interject_coordinator(&restored, &task, Some(context.clone()));
        assert!(coordinator.restore_answer().unwrap());
        // Only the restored message is claimed. A later append remains available.
        let visible = restored.interject.snapshot("session");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].1.message, "after restart");
        let answer = rx.recv().await.unwrap();
        assert_eq!(answer.stdout, "[user_interjection]\nbefore crash");
        context
            .finish(&crate::daemon::recovery::Outcome::Ask(answer))
            .unwrap();
        assert!(!coordinator.restore_answer().unwrap());
        assert_eq!(restored.interject.queued_text("session"), "after restart");
        let from_disk = super::test_state(dir.path());
        assert_eq!(from_disk.interject.queued_text("session"), "after restart");
    }

    #[test]
    fn the_update_prompt_skips_a_dismissed_version_but_not_a_newer_one() {
        use crate::update::state::UpdateState;
        // Far above any real release, so "newer than this build" holds whatever the crate version is.
        let mut state = UpdateState {
            latest_version: "99.0.0".into(),
            ..Default::default()
        };
        assert!(update_snapshot_from_state(&state).available);

        state.dismissed_versions = vec!["99.0.0".into()];
        let dismissed = update_snapshot_from_state(&state);
        assert!(
            !dismissed.available,
            "a dismissed version is not prompted for"
        );
        assert_eq!(dismissed.latest_version, "99.0.0", "Settings still sees it");

        state.latest_version = "99.0.1".into();
        assert!(
            update_snapshot_from_state(&state).available,
            "the next release prompts again"
        );
        // A release that is not newer than this build never prompts, dismissed or not.
        state.latest_version = "0.0.1".into();
        assert!(!update_snapshot_from_state(&state).available);
    }

    /// `Status` lists the live IM connections. It used to queue behind the lock a router connect
    /// held, so one hung Slack handshake after a live update made the whole daemon look dead. The
    /// iOS gateway is built the same way and gets the same guarantee.
    #[tokio::test]
    async fn status_is_answered_while_a_channel_is_still_connecting() {
        use crate::ipc::{ClientMsg, ServerMsg};
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        // Connects that never finish: every attempt is held for the whole test.
        let connecting = (
            state.dd_router.begin_connect().await,
            state.fs_router.begin_connect().await,
            state.tg_router.begin_connect().await,
            state.sl_router.begin_connect().await,
            state.ios.begin_connect().await,
        );
        // Everything else that must never wait for a connect is a plain synchronous read, or an
        // invalidation, so none of it can queue either.
        assert!(super::ios_gateway(&state).is_none());
        assert!(super::active_im_connections(&state).is_empty());
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::stop_ios_gateway(&state),
        )
        .await
        .expect("shutdown does not wait for a gateway that is still being built");

        let (client, server) = tokio::io::duplex(64 * 1024);
        let (server_read, server_write) = tokio::io::split(server);
        let mut reader: super::Reader = Box::new(tokio::io::BufReader::new(server_read));
        let mut writer: super::Writer = Box::new(server_write);
        let (client_read, mut client_write) = tokio::io::split(client);
        let mut client_read = tokio::io::BufReader::new(client_read);

        let serving = super::control_loop(&mut reader, &mut writer, &state);
        let asking = async {
            crate::ipc::write_msg(&mut client_write, &ClientMsg::Status)
                .await
                .unwrap();
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                crate::ipc::read_msg::<_, ServerMsg>(&mut client_read),
            )
            .await
        };
        let reply = tokio::select! {
            _ = serving => panic!("the control loop ended without answering"),
            reply = asking => reply,
        };

        match reply {
            Ok(Ok(Some(ServerMsg::Status(info)))) => assert!(info.im_connections.is_empty()),
            other => panic!("Status was not answered while a channel connected: {other:?}"),
        }
        drop(connecting);
    }

    #[test]
    fn explicit_channel_testing_never_succeeds_through_a_local_popup() {
        use crate::development::{
            build::BuildInfo,
            verification::{Delivery, VerificationInfo},
        };
        let root = std::path::PathBuf::from("/fixture");
        let mut info = VerificationInfo {
            id: "fixture".into(),
            worktree: root.clone(),
            delivery: Delivery::Channels,
            relay: false,
            local_popup: false,
            test_profile: None,
            diagnostics: None,
            build: BuildInfo {
                version: 1,
                worktree: root.clone(),
                binary: root.join("AskHuman"),
                source_fingerprint: "s".into(),
                binary_fingerprint: "b".into(),
                git_commit: None,
                created_at_ms: 0,
            },
        };
        let config = AppConfig::default();
        assert!(development_popup_enabled(&config, None, true));
        assert!(!development_popup_enabled(&config, Some(&info), true));
        info.delivery = Delivery::Local;
        assert!(development_popup_enabled(&config, Some(&info), true));
        assert!(!development_popup_enabled(&config, Some(&info), false));
        // On the formal daemon (`relay: true`), a relayed Dev ask must never open a second popup.
        info.relay = true;
        info.local_popup = true;
        assert!(!development_popup_enabled(&config, Some(&info), true));
        info.relay = false;
        info.local_popup = false;
        info.delivery = Delivery::LocalOnly;
        assert!(development_popup_enabled(&config, Some(&info), true));
        let mut no_popup = AppConfig::default();
        no_popup.channels.popup.enabled = false;
        assert!(!development_popup_enabled(&no_popup, Some(&info), true));
        info.delivery = Delivery::Local;
        assert!(!development_popup_enabled(&no_popup, Some(&info), true));
        info.delivery = Delivery::Remote;
        assert!(!development_popup_enabled(&config, Some(&info), true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restoring_an_ask_or_resolving_its_pid_cannot_overrule_a_later_codex_check() {
        use super::{record_ask_activity, AskReport};
        use crate::agents::codex_cli::ThreadState;

        for status in [
            ThreadState::Unverified,
            ThreadState::Idle,
            ThreadState::Unloaded,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = super::test_state(dir.path());
            let agents = &state.agents;
            let sid = "shared-cli";
            let report = |event, pid| {
                record_ask_activity(
                    &state,
                    AgentKind::Codex,
                    sid,
                    pid,
                    None,
                    marks_session_working(true, false, None),
                    event,
                )
            };
            assert!(!report(AskReport::Restored, None));
            assert!(report(AskReport::NewShell, None));
            let check = agents.begin_codex_check(sid).unwrap();
            let prior = (status == ThreadState::Idle).then_some("previous");
            assert!(agents.record_codex_check(sid, check, status, prior));
            assert!(report(AskReport::Restored, None));
            assert_eq!(agents.with_codex_work(sid, || ()), Err(status));
            assert!(report(AskReport::ProcessResolved, Some(std::process::id())));
            assert_eq!(agents.with_codex_work(sid, || ()), Err(status));
            assert!(report(AskReport::NewShell, None));
            assert!(agents.with_codex_work(sid, || ()).is_ok());
        }
    }

    #[test]
    fn a_failure_card_never_reads_as_its_agent_working_again() {
        // With "send on demand" every ordinary question registers its Agent as working ...
        assert!(marks_session_working(true, false, None));
        assert!(marks_session_working(true, false, Some("a-tool-call-id")));
        assert!(!marks_session_working(false, false, None));
        assert!(
            !marks_session_working(true, true, None),
            "an MCP call never registers"
        );
        // ... but the daemon's own cards and their feedback do not: they belong to a session that
        // has just failed, and the card withdraws itself as soon as that session is not idle.
        let card = crate::agents::failure::card_id(AgentKind::Cursor, "session", "result");
        assert!(!marks_session_working(true, false, Some(&card)));
        let feedback = crate::agents::failure::feedback_id("result");
        assert!(!marks_session_working(true, false, Some(&feedback)));
    }

    #[test]
    fn an_owned_note_never_registers_its_agent_as_working() {
        for id in ["note/x", "cursor-away-report/x"] {
            assert!(!marks_session_working(true, false, Some(id)));
        }
    }

    #[test]
    fn an_environment_conversation_is_adopted_only_when_a_hook_registered_it() {
        use super::antigravity_session_from_candidate as adopt;
        use crate::agents::registry::AgentRegistry;
        const LIVE: &str = "3f1c2a9e-8d4b-4a7e-9c1d-5b6e7f8a9b0c";
        const INHERITED: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
        let agents = AgentRegistry::new();
        agents.upsert_working(
            AgentKind::Antigravity,
            LIVE,
            None,
            Some("/work/project".into()),
        );
        let kind = Some("antigravity");

        assert_eq!(
            adopt(kind, None, Some(LIVE), &agents).as_deref(),
            Some(LIVE)
        );
        // A conversation the hooks never saw (an inherited variable, a hook-less install) is not
        // a session: the call keeps its family alone.
        assert_eq!(adopt(kind, None, Some(INHERITED), &agents), None);
        assert_eq!(adopt(kind, None, None, &agents), None);
        // The same id registered for another family says nothing about this one.
        let other = AgentRegistry::new();
        other.upsert_working(AgentKind::Codex, LIVE, None, None);
        assert_eq!(adopt(kind, None, Some(LIVE), &other), None);
        assert_eq!(adopt(Some("codex"), None, Some(LIVE), &agents), None);
        assert_eq!(adopt(None, None, Some(LIVE), &agents), None);
        // A session the caller already has authority for is never replaced by a candidate.
        assert_eq!(adopt(kind, Some(INHERITED), Some(LIVE), &agents), None);
    }

    #[test]
    fn popup_delivery_requires_channel_and_display() {
        let mut config = AppConfig::default();
        assert!(popup_should_dispatch(&config, true));
        assert!(!popup_should_dispatch(&config, false));

        config.channels.popup.enabled = false;
        assert!(!popup_should_dispatch(&config, true));
        assert!(!popup_should_dispatch(&config, false));
    }

    #[test]
    fn popup_prewarm_requires_popup_channel() {
        let mut config = AppConfig::default();
        assert!(popup_prewarm_requested(&config));

        config.channels.popup.enabled = false;
        assert!(!popup_prewarm_requested(&config));

        config.channels.popup.enabled = true;
        config.general.popup_prewarm = false;
        assert!(!popup_prewarm_requested(&config));
    }

    #[test]
    fn im_delivery_falls_back_only_when_popup_cannot_receive() {
        let available = ["dingding", "feishu", "telegram", "slack"];
        let none = Vec::<String>::new();

        assert_eq!(
            select_im_delivery_candidates(false, &available, Some("popup"), &none, true),
            available
        );
        assert!(
            select_im_delivery_candidates(true, &available, Some("popup"), &none, true).is_empty()
        );
        assert_eq!(
            select_im_delivery_candidates(true, &available, Some("popup"), &none, false),
            available
        );
        assert_eq!(
            select_im_delivery_candidates(true, &available, None, &none, false),
            available
        );
        assert_eq!(
            select_im_delivery_candidates(true, &available, Some("disabled-channel"), &none, false,),
            available
        );
    }

    #[test]
    fn im_delivery_prefers_valid_active_and_watch_candidates() {
        let available = ["dingding", "feishu", "telegram", "slack"];
        assert_eq!(
            select_im_delivery_candidates(true, &available, Some("feishu"), &[], false),
            vec!["feishu"]
        );
        assert_eq!(
            select_im_delivery_candidates(
                true,
                &available,
                Some("popup"),
                &["slack".to_string()],
                false,
            ),
            vec!["slack"]
        );
        assert_eq!(
            select_im_delivery_candidates(
                true,
                &available,
                Some("feishu"),
                &["slack".to_string()],
                false,
            ),
            vec!["feishu", "slack"]
        );
    }

    #[test]
    fn ios_is_a_candidate_whenever_it_can_deliver_whatever_the_slot_says() {
        let available = ["dingding", "feishu"];
        // On-demand sending on, the slot on the local popup: IMs are excluded, iOS is not.
        let none = select_im_delivery_candidates(true, &available, Some("popup"), &[], true);
        assert!(none.is_empty());
        assert_eq!(with_ios(none, true), vec!["ios"]);
        // The slot on an IM, or on-demand sending off: iOS comes after the IM candidates.
        assert_eq!(
            with_ios(
                select_im_delivery_candidates(true, &available, Some("feishu"), &[], true),
                true
            ),
            vec!["feishu", "ios"]
        );
        assert_eq!(
            with_ios(
                select_im_delivery_candidates(false, &available, Some("popup"), &[], true),
                true
            ),
            vec!["dingding", "feishu", "ios"]
        );
        // The "Popup unavailable" fallback still only widens the IM choice.
        assert_eq!(
            with_ios(
                select_im_delivery_candidates(true, &available, Some("popup"), &[], false),
                true
            ),
            vec!["dingding", "feishu", "ios"]
        );
        // No phone to deliver to (or the channel is off): no iOS candidate; no duplicates either.
        assert!(with_ios(Vec::new(), false).is_empty());
        assert_eq!(with_ios(vec!["ios"], true), vec!["ios"]);
    }

    #[test]
    fn a_scoped_request_reaches_only_its_channel_when_that_channel_can_deliver() {
        let available = ["dingding", "feishu", "telegram"];
        assert_eq!(scoped_candidates("feishu", &available), vec!["feishu"]);
        assert_eq!(scoped_candidates("dingding", &available), vec!["dingding"]);
        // A channel that is off or incomplete is not available, so there is nothing to deliver to
        // (the request then fails with "no channel" instead of reaching a different channel).
        assert!(scoped_candidates("slack", &available).is_empty());
        assert!(scoped_candidates("feishu", &[]).is_empty());
        // iOS is never part of a scoped request, and an unknown id matches nothing.
        assert!(scoped_candidates("ios", &available).is_empty());
        assert!(scoped_candidates("", &available).is_empty());
    }

    #[tokio::test]
    async fn im_agent_resolution_uses_known_kind_without_waiting() {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        assert_eq!(
            agent_kind_for_im(Some(AgentKind::Claude), true, Some(rx)).await,
            Some(AgentKind::Claude)
        );
    }

    #[tokio::test]
    async fn im_agent_resolution_accepts_async_mcp_result() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(Some(AgentKind::Codex)).unwrap();
        assert_eq!(
            agent_kind_for_im(None, true, Some(rx)).await,
            Some(AgentKind::Codex)
        );
    }

    #[tokio::test]
    async fn non_mcp_request_does_not_wait_for_agent_resolution() {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        assert_eq!(agent_kind_for_im(None, false, Some(rx)).await, None);
    }

    #[test]
    fn inbound_claim_is_exclusive() {
        let reg = InboundRegistry::default();
        let a = reg.claim("feishu").expect("first claim succeeds");
        assert!(
            reg.claim("feishu").is_none(),
            "a second claim is blocked while the first is held"
        );
        reg.release("feishu", &a);
        assert!(
            reg.claim("feishu").is_some(),
            "the channel can be re-claimed once the owner releases it"
        );
    }

    #[test]
    fn inbound_release_is_identity_safe() {
        // 配置变更场景：take 出旧 stop 释放认领 → 新监听重新认领 → 旧任务**之后**才退出并尝试
        // 释放。释放必须按身份判定，绝不能把「新监听」的认领误删（否则会重复 spawn）。
        let reg = InboundRegistry::default();
        let old = reg.claim("feishu").expect("old listener claims");
        let taken = reg
            .take("feishu")
            .expect("config change takes current stop");
        assert!(Arc::ptr_eq(&old, &taken));
        let new = reg
            .claim("feishu")
            .expect("new listener re-claims after take");
        reg.release("feishu", &old); // 旧任务迟到的释放
        assert!(
            reg.claim("feishu").is_none(),
            "the new listener's claim must survive a stale release from the old task"
        );
        reg.release("feishu", &new);
        assert!(reg.claim("feishu").is_some());
    }

    #[test]
    fn pending_launch_matches_id_or_prompt_hash_but_requires_kind_and_cwd() {
        let item = PendingLaunchWatch {
            id: "launch-1".into(),
            channel: Some("feishu".into()),
            ios: None,
            kind: AgentKind::Codex,
            cwd: "/tmp/project".into(),
            task_sha256: "hash-1".into(),
            source_session_id: None,
            created_at: 1,
        };
        assert!(pending_launch_matches(
            &item,
            AgentKind::Codex,
            Some("/tmp/project"),
            Some("launch-1"),
            None
        ));
        assert!(pending_launch_matches(
            &item,
            AgentKind::Codex,
            Some("/tmp/project"),
            None,
            Some("hash-1")
        ));
        assert!(!pending_launch_matches(
            &item,
            AgentKind::Claude,
            Some("/tmp/project"),
            Some("launch-1"),
            None
        ));
        assert!(!pending_launch_matches(
            &item,
            AgentKind::Codex,
            Some("/tmp/other"),
            Some("launch-1"),
            None
        ));
    }

    #[test]
    fn a_waiting_task_names_the_folder_of_its_launch_id() {
        let pending = Mutex::new(vec![PendingLaunchWatch {
            id: "launch-1".into(),
            channel: None,
            ios: None,
            kind: AgentKind::Antigravity,
            cwd: "/tmp/project".into(),
            task_sha256: "hash-1".into(),
            source_session_id: None,
            created_at: 1,
        }]);
        assert_eq!(
            pending_launch_cwd(&pending, AgentKind::Antigravity, "launch-1").as_deref(),
            Some("/tmp/project")
        );
        assert_eq!(
            pending_launch_cwd(&pending, AgentKind::Antigravity, "launch-2"),
            None
        );
        assert_eq!(
            pending_launch_cwd(&pending, AgentKind::Codex, "launch-1"),
            None
        );
    }

    /// An `agy` outside a trusted workspace reports no directory at all; the launch id alone is
    /// still unique, the prompt hash alone is not.
    #[test]
    fn pending_launch_pairs_by_id_when_the_agent_reports_no_directory() {
        let item = PendingLaunchWatch {
            id: "launch-1".into(),
            channel: None,
            ios: None,
            kind: AgentKind::Antigravity,
            cwd: "/tmp/project".into(),
            task_sha256: "hash-1".into(),
            source_session_id: None,
            created_at: 1,
        };
        assert!(pending_launch_matches(
            &item,
            AgentKind::Antigravity,
            None,
            Some("launch-1"),
            None
        ));
        assert!(!pending_launch_matches(
            &item,
            AgentKind::Antigravity,
            None,
            Some("launch-2"),
            Some("hash-1")
        ));
        assert!(!pending_launch_matches(
            &item,
            AgentKind::Antigravity,
            None,
            None,
            Some("hash-1")
        ));
        assert!(!pending_launch_matches(
            &item,
            AgentKind::Codex,
            None,
            Some("launch-1"),
            None
        ));
    }

    #[test]
    fn workspace_picker_starts_with_five_and_show_more() {
        let workspaces = (0..7)
            .map(|index| crate::agents::workspaces::Workspace {
                path: format!("/tmp/project-{index}"),
                label: format!("project-{index}"),
                last_used_at: 7 - index,
                agents: vec![],
                pinned: false,
                hidden: false,
            })
            .collect::<Vec<_>>();
        let compact = task_workspace_options(workspaces.clone(), true, Lang::Zh);
        assert_eq!(compact.len(), 6);
        assert_eq!(compact.last().unwrap().id, crate::select::MORE_OPTION_ID);
        let expanded = task_workspace_options(workspaces, false, Lang::Zh);
        assert_eq!(expanded.len(), 7);
        assert!(!expanded
            .iter()
            .any(|option| option.id == crate::select::MORE_OPTION_ID));
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_temp_dirs_ignores_symlinks_and_removes_real_expired_dirs() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let victim = root.path().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep.txt"), b"important").unwrap();

        // Symlinked base directory must never be traversed or deleted.
        let sym_base = root.path().join("sym-base");
        symlink(&victim, &sym_base).unwrap();
        super::cleanup_temp_dirs_in(&sym_base, std::time::Duration::ZERO);
        assert!(victim.join("keep.txt").exists());

        // Real base with one symlinked child and one real child.
        let real_base = root.path().join("real-base");
        let real_child = real_base.join("expired");
        std::fs::create_dir_all(&real_child).unwrap();
        std::fs::write(real_child.join("old.tmp"), b"x").unwrap();
        let sym_child = real_base.join("sym-child");
        symlink(&victim, &sym_child).unwrap();

        super::cleanup_temp_dirs_in(&real_base, std::time::Duration::ZERO);
        assert!(
            !real_child.exists(),
            "real expired directory should be removed"
        );
        assert!(
            victim.join("keep.txt").exists(),
            "symlink target must remain intact"
        );
        assert!(std::fs::symlink_metadata(&sym_child).is_ok());
    }

    // Publishing a title also persists the agent registry under the resolved target.
    fn with_title_files(dir: &std::path::Path, test: impl FnOnce()) {
        let _env = crate::development::testkit::process_env_lock();
        let _pinned = crate::development::testkit::pin_isolated_target(dir);
        crate::agents::session_titles::with_test_file(&dir.join("session-titles.json"), test);
    }

    #[test]
    fn set_session_title_enforces_ownership_updates_registry_and_pushes_to_open_popup() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        with_title_files(dir.path(), || {
            // Load the file-backed registry only after pinning the temporary target.
            let mut state = super::test_state(dir.path());
            Arc::get_mut(&mut state).unwrap().agents = Arc::new(super::AgentRegistry::load(&[]));

            // 1. Antigravity candidate without an active session is rejected.
            let skipped = rt.block_on(super::handle_set_session_title(
                &state,
                "antigravity",
                "",
                Some("00000000-0000-0000-0000-000000000001"),
                None,
                Some("Should be ignored"),
                None,
                false,
            ));
            assert_eq!(skipped, "skipped: no active session matched");
            assert_eq!(
                crate::agents::session_titles::get(
                    AgentKind::Antigravity,
                    "00000000-0000-0000-0000-000000000001",
                ),
                None
            );

            // 2. Register an active Antigravity session and an in-flight popup request for it.
            let sid = "00000000-0000-0000-0000-000000000001";
            state.agents.apply_event(
                AgentKind::Antigravity,
                crate::agents::LifecycleEvent::TurnStart,
                sid,
                None,
                Some("/repo/demo".into()),
                100,
            );
            let task: crate::ipc::TaskRequest = serde_json::from_value(serde_json::json!({
                "message": {"text": "Continue?"},
                "questions": [{"message": "Proceed?", "options": []}],
                "isMarkdown": true,
                "project": "/repo/demo",
                "source": "Antigravity",
                "lang": "en",
                "agentKind": "antigravity",
                "agentSessionId": sid
            }))
            .unwrap();
            let (entry, _rx) = state.registry.create(task, None);
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            *entry.gui.lock().unwrap() = Some(tx);

            let updated = rt.block_on(super::handle_set_session_title(
                &state,
                "antigravity",
                "",
                Some(sid),
                None,
                Some("Task Two: Verify Title"),
                None,
                false,
            ));
            assert!(updated.starts_with("updated antigravity:00000000: Task Two: Verify Title"));
            assert!(dir.path().join("agents.json").is_file());
            assert_eq!(
                state
                    .agents
                    .cached_session_title(AgentKind::Antigravity, sid)
                    .as_deref(),
                Some("Task Two: Verify Title")
            );
            match rx
                .try_recv()
                .expect("popup should receive live title update")
            {
                crate::ipc::ServerMsg::PopupSessionTitle { request_id, title } => {
                    assert_eq!(request_id, entry.request_id);
                    assert_eq!(title, "Task Two: Verify Title");
                }
                other => panic!("unexpected popup msg: {other:?}"),
            }

            // 3. Clearing removes the explicit title from store and registry.
            let cleared = rt.block_on(super::handle_set_session_title(
                &state,
                "antigravity",
                "",
                Some(sid),
                None,
                None,
                None,
                false,
            ));
            assert_eq!(cleared, "cleared antigravity:00000000");
            assert_eq!(
                crate::agents::session_titles::get(AgentKind::Antigravity, sid),
                None
            );
        });
    }

    /// Lets the native writes the handler started run to their end: the stand-in writer answers
    /// at once, so a few turns of the (single-threaded) test runtime finish them.
    fn settle(rt: &tokio::runtime::Runtime) {
        rt.block_on(async {
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        });
    }

    fn native_recording(
        outcome: crate::agents::native_title::Outcome,
    ) -> Arc<crate::agents::native_title::Recording> {
        let recording = Arc::new(crate::agents::native_title::Recording::default());
        *recording.outcome.lock().unwrap() = outcome;
        recording
    }

    #[test]
    fn a_title_is_written_into_the_agent_once_and_a_changed_title_is_written_again() {
        use crate::agents::native_title::Outcome;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let recording = native_recording(Outcome::Written);
        let state = super::test_state_with_native(dir.path(), recording.clone());
        let sid = "cursor-native-1";
        state.agents.apply_event(
            AgentKind::Cursor,
            crate::agents::LifecycleEvent::TurnStart,
            sid,
            None,
            Some("/repo".into()),
            100,
        );

        with_title_files(dir.path(), || {
            let set = |title: &str| {
                let reply = rt.block_on(super::handle_set_session_title(
                    &state,
                    "cursor",
                    sid,
                    None,
                    None,
                    Some(title),
                    None,
                    false,
                ));
                settle(&rt);
                reply
            };

            let reply = set("Task 1");
            assert!(reply.ends_with("(native write started)"), "{reply}");
            {
                let requests = recording.requests.lock().unwrap();
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].kind, AgentKind::Cursor);
                assert_eq!(requests[0].session_id, sid);
                assert_eq!(requests[0].title, "Task 1");
            }
            let entry = crate::agents::session_titles::get_entry(AgentKind::Cursor, sid).unwrap();
            assert_eq!(entry.native_synced_title.as_deref(), Some("Task 1"));

            // The Agent shows this title already: there is nothing more to write.
            let reply = set("Task 1");
            assert!(!reply.contains("native"), "{reply}");
            assert_eq!(recording.requests.lock().unwrap().len(), 1);

            // A changed title is a new write.
            let reply = set("Task 2");
            assert!(reply.ends_with("(native write started)"), "{reply}");
            assert_eq!(recording.requests.lock().unwrap().len(), 2);
            let entry = crate::agents::session_titles::get_entry(AgentKind::Cursor, sid).unwrap();
            assert_eq!(entry.native_synced_title.as_deref(), Some("Task 2"));

            // Clearing withdraws what may still wait for the Agent.
            rt.block_on(super::handle_set_session_title(
                &state, "cursor", sid, None, None, None, None, false,
            ));
            assert_eq!(
                *recording.withdrawn.lock().unwrap(),
                vec![(AgentKind::Cursor, sid.to_string())]
            );
        });
    }

    #[test]
    fn a_title_is_not_written_into_an_agent_that_has_no_channel_or_when_the_switches_are_off() {
        use crate::agents::native_title::Outcome;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let recording = native_recording(Outcome::Written);
        let state = super::test_state_with_native(dir.path(), recording.clone());
        for kind in [AgentKind::Cursor, AgentKind::Grok, AgentKind::Pi] {
            state.agents.apply_event(
                kind,
                crate::agents::LifecycleEvent::TurnStart,
                "s1",
                None,
                Some("/repo".into()),
                100,
            );
        }

        with_title_files(dir.path(), || {
            let set = |agent: &str, title: &str| {
                let reply = rt.block_on(super::handle_set_session_title(
                    &state,
                    agent,
                    "s1",
                    None,
                    None,
                    Some(title),
                    None,
                    false,
                ));
                settle(&rt);
                reply
            };

            // Antigravity is written by the command itself.
            assert!(!set("antigravity", "Anything").contains("native"));
            assert!(recording.requests.lock().unwrap().is_empty());

            // The native switch and the master switch each hold the write back.
            state.config.lock().unwrap().session_title.sync_native = false;
            assert!(!set("cursor", "Held back").contains("native"));
            assert!(!set("pi", "Held back").contains("native"));
            state.config.lock().unwrap().session_title.sync_native = true;
            state.config.lock().unwrap().session_title.enabled = Some(false);
            assert!(!set("cursor", "Held back too").contains("native"));
            assert!(recording.requests.lock().unwrap().is_empty());

            state.config.lock().unwrap().session_title.enabled = Some(true);
            assert!(set("cursor", "Now allowed").ends_with("(native write started)"));
            assert_eq!(recording.requests.lock().unwrap().len(), 1);
        });
    }

    #[test]
    fn a_dsh_title_is_written_through_the_host_that_reported_the_session() {
        use crate::agents::native_title::Outcome;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let recording = native_recording(Outcome::Written);
        let state = super::test_state_with_native(dir.path(), recording.clone());
        let sid = "dsh-native-1";
        state.agents.apply_event(
            AgentKind::Dsh,
            crate::agents::LifecycleEvent::TurnStart,
            sid,
            Some(4242),
            Some("/repo".into()),
            100,
        );

        with_title_files(dir.path(), || {
            let set = |title: &str| {
                let reply = rt.block_on(super::handle_set_session_title(
                    &state,
                    "dsh",
                    sid,
                    None,
                    None,
                    Some(title),
                    None,
                    false,
                ));
                settle(&rt);
                reply
            };

            let reply = set("Task 1");
            assert!(reply.ends_with("(native write started)"), "{reply}");
            {
                let requests = recording.requests.lock().unwrap();
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].kind, AgentKind::Dsh);
                assert_eq!(requests[0].session_id, sid);
                assert_eq!(requests[0].title, "Task 1");
                // The host that reported the session is the first one asked to take the title.
                assert_eq!(requests[0].host_pid, Some(4242));
            }
            let entry = crate::agents::session_titles::get_entry(AgentKind::Dsh, sid).unwrap();
            assert_eq!(entry.native_synced_title.as_deref(), Some("Task 1"));

            // The session shows this title already: there is nothing more to write.
            assert!(!set("Task 1").contains("native"));
            assert_eq!(recording.requests.lock().unwrap().len(), 1);

            // The switch of the Agent's own interface holds the write back.
            state.config.lock().unwrap().session_title.sync_native = false;
            assert!(!set("Task 2").contains("native"));
            assert_eq!(recording.requests.lock().unwrap().len(), 1);
        });
    }

    #[test]
    fn only_a_title_the_agent_took_counts_as_shown_there() {
        use crate::agents::native_title::Outcome;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let recording = native_recording(Outcome::Queued);
        let state = super::test_state_with_native(dir.path(), recording.clone());
        let sid = "claude-native-1";
        state.agents.apply_event(
            AgentKind::Claude,
            crate::agents::LifecycleEvent::TurnStart,
            sid,
            None,
            Some("/repo".into()),
            100,
        );

        with_title_files(dir.path(), || {
            for (round, outcome) in [
                Outcome::Queued,
                Outcome::Skipped("the app is closed".into()),
                Outcome::Failed("boom".into()),
            ]
            .into_iter()
            .enumerate()
            {
                *recording.outcome.lock().unwrap() = outcome;
                let reply = rt.block_on(super::handle_set_session_title(
                    &state,
                    "claude",
                    sid,
                    None,
                    None,
                    Some("Task 1"),
                    None,
                    false,
                ));
                settle(&rt);
                // Not shown yet, so the same title is offered to the Agent again.
                assert!(reply.ends_with("(native write started)"), "{reply}");
                assert_eq!(recording.requests.lock().unwrap().len(), round + 1);
                let entry =
                    crate::agents::session_titles::get_entry(AgentKind::Claude, sid).unwrap();
                assert_eq!(entry.native_synced_title, None);
            }
        });
    }

    #[test]
    fn antigravity_title_publication_preserves_a_manual_name_without_claiming_it() {
        use crate::agents::{
            native_title::Outcome, session_titles, title, title_sync::NativeTitleResult,
        };
        use NativeTitleResult::{AntigravityApplied, AntigravityProtected};
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let writer = native_recording(Outcome::Written);
        let state = super::test_state_with_native(dir.path(), writer.clone());
        let kind = AgentKind::Antigravity;
        let sid = "antigravity-protection";
        let set = |agent, name, result: NativeTitleResult| {
            let report = NativeTitleResult::from_event(result.event());
            assert_eq!(report, Some(result));
            rt.block_on(super::handle_set_session_title(
                &state,
                agent,
                sid,
                None,
                None,
                Some(name),
                report,
                false,
            ))
        };
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            assert!(set("claude", "Wrong", AntigravityApplied).starts_with("skipped:"));
            assert!(set("antigravity", "First", AntigravityApplied).contains("confirmed"));
            let entry = session_titles::get_entry(kind, sid).unwrap();
            assert_eq!(entry.native_synced_title.as_deref(), Some("First"));
            assert!(set("antigravity", "By hand", AntigravityProtected).contains("kept"));
            assert!(session_titles::get_entry(kind, sid).is_none());
            assert!(session_titles::entries_snapshot().is_empty());
            let resolved =
                title::resolve_popup_title_tiered(kind, sid, None, &Default::default()).unwrap();
            assert_eq!(resolved.title, "By hand");
            assert_eq!(resolved.tier, title::TitleTier::ManualNative);
            assert!(writer.requests.lock().unwrap().is_empty());
            assert!(session_titles::clear(kind, sid));
            assert!(session_titles::antigravity_manual_title(sid).is_none());
        });
    }

    #[test]
    fn claude_titles_follow_agent_changes_but_yield_to_manual_names_before_and_after_queueing() {
        use crate::agents::{native_title::Outcome, session_paths, session_titles, LifecycleEvent};
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let writer = native_recording(Outcome::Queued);
        let state = super::test_state_with_native(dir.path(), writer.clone());
        let kind = AgentKind::Claude;
        let sid = "claude-title-protection";
        let path = dir.path().join(format!("{sid}.jsonl"));
        let rename = |name: &str| {
            std::fs::write(
                &path,
                serde_json::json!({"type":"custom-title", "customTitle":name}).to_string(),
            )
            .unwrap();
        };
        rename("Long-running project");
        session_paths::register(kind, sid, &path.to_string_lossy(), None).unwrap();
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 100);
        let set = |name| {
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                "claude",
                sid,
                None,
                None,
                Some(name),
                None,
                false,
            ));
            settle(&rt);
            reply
        };
        with_title_files(dir.path(), || {
            let protected = set("First task");
            assert!(protected.contains("Stop automatic naming"));
            assert_eq!(set("Long-running project"), protected);
            assert!(session_titles::get_entry(kind, sid).is_none());
            assert_eq!(
                state.agents.cached_session_title(kind, sid).as_deref(),
                Some("Long-running project")
            );
            assert!(writer.requests.lock().unwrap().is_empty());

            std::fs::write(&path, r#"{"type":"ai-title","aiTitle":"Generated"}"#).unwrap();
            assert!(set("First task").contains("native write started"));
            rename("First task");
            assert!(!set("First task").contains("native write started"));
            for name in ["Next task", "Latest task"] {
                assert!(set(name).contains("native write started"));
                let entry = session_titles::get_entry(kind, sid).unwrap();
                assert_eq!(entry.title, name);
                assert_eq!(entry.native_synced_title.as_deref(), Some("First task"));
            }
            rename("Personal name");
            assert_eq!(set("Another task"), protected);
            assert!(session_titles::get_entry(kind, sid).is_none());
            assert_eq!(
                state.agents.cached_session_title(kind, sid).as_deref(),
                Some("Personal name")
            );
            assert_eq!(writer.requests.lock().unwrap().len(), 3);
            assert_eq!(writer.withdrawn.lock().unwrap().len(), 3);
        });
    }

    #[test]
    fn codex_desktop_title_waits_for_the_owner_and_preserves_its_manual_refusal() {
        use crate::agents::{native_title::Outcome, session_titles, title_sync::CodexTitleResult};
        let dir = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(dir.path().join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT, title TEXT, name TEXT, archived INTEGER, source TEXT, originator TEXT);
            INSERT INTO threads VALUES ('desktop', 'Request', 'Generated', 0, 'vscode', 'Codex Desktop'),
            ('cli', 'Request', NULL, 0, 'cli', 'codex_cli_rs');").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let writer = native_recording(Outcome::Written);
        let state = super::test_state_with_native(dir.path(), writer.clone());
        state.config.lock().unwrap().codex_desktop.codex_home =
            dir.path().to_string_lossy().into_owned();
        let store = dir.path().join("titles.json");
        let propose = |supports_result: bool| {
            rt.block_on(async {
                let mut request = serde_json::json!({
                    "type": "agentEvent", "agent": "codex", "session_id": "desktop",
                    "event": "set-title", "title": "Task"
                });
                // A long-lived MCP from before codexResult only sends the original fields.
                if supports_result {
                    request["mcp_codex_result"] = true.into();
                }
                let mut reader: super::Reader =
                    Box::new(std::io::Cursor::new(format!("{request}\n")));
                let (response, server) = tokio::io::duplex(4096);
                let mut writer: super::Writer = Box::new(server);
                super::control_loop(&mut reader, &mut writer, &state).await;
                drop(writer);
                let mut response = tokio::io::BufReader::new(response);
                match crate::ipc::read_msg(&mut response).await.unwrap() {
                    Some(crate::ipc::ServerMsg::Final { stdout, .. }) => stdout,
                    other => panic!("expected a title handoff, got {other:?}"),
                }
            })
        };
        let set = |sid: &str, title: &str, result: Option<CodexTitleResult>| {
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                "codex",
                sid,
                None,
                None,
                Some(title),
                result.map(super::NativeTitleResult::Codex),
                false,
            ));
            settle(&rt);
            reply
        };
        session_titles::with_test_file(&store, || {
            let entry = || session_titles::get_entry(AgentKind::Codex, "desktop");
            let legacy = propose(false);
            assert!(legacy.contains("mcp__codex_app__set_thread_title"));
            assert!(legacy.contains("AskHuman agents title --codex-"));
            assert!(!legacy.contains("set_session_title"));
            let current = propose(true);
            assert!(current.contains("set_session_title with codexResult"));
            assert!(!current.contains("agents title"));
            assert!(entry().is_none());
            assert!(set("desktop", "Task", Some(CodexTitleResult::Applied)).starts_with("skipped:"));
            db.execute_batch("UPDATE threads SET name='Task' WHERE id='desktop'")
                .unwrap();
            assert!(set("desktop", "Task", Some(CodexTitleResult::Applied)).contains("confirmed"));
            assert_eq!(
                entry().unwrap().native_synced_title.as_deref(),
                Some("Task")
            );
            assert!(set("desktop", "Task", None).starts_with("unchanged"));
            assert!(set("desktop", "New task", None).contains("mcp__codex_app__set_thread_title"));
            assert_eq!(entry().unwrap().title, "Task");
            db.execute_batch("UPDATE threads SET name='My name' WHERE id='desktop'")
                .unwrap();
            let stop = set("desktop", "New task", Some(CodexTitleResult::Protected));
            assert!(stop.contains("Do not call set_session_title"));
            assert!(entry().is_none());
            assert!(session_titles::entries_snapshot().is_empty());
            assert_eq!(set("desktop", "Later", None), stop);
            assert_eq!(
                set("desktop", "Later", Some(CodexTitleResult::Unavailable)),
                stop
            );
            assert!(writer.requests.lock().unwrap().is_empty());

            assert!(set("cli", "CLI task", None).contains("native write started"));
            session_titles::clear(AgentKind::Codex, "desktop");
            assert!(
                set("desktop", "Older app", Some(CodexTitleResult::Unavailable))
                    .contains("native write started")
            );
            state.config.lock().unwrap().session_title.sync_native = false;
            assert!(set("desktop", "Local only", None).starts_with("updated"));
            assert_eq!(entry().unwrap().title, "Local only");
            assert_eq!(writer.requests.lock().unwrap().len(), 2);
        });
    }

    #[test]
    fn codex_last_writer_wins_across_explicit_title_and_sqlite_manual_rename() {
        let dir = tempfile::tempdir().unwrap();
        let codex_home = dir.path().join("codex");
        std::fs::create_dir_all(&codex_home).unwrap();
        let db = rusqlite::Connection::open(codex_home.join("state_5.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, name TEXT, cwd TEXT NOT NULL)",
            [],
        )
        .unwrap();
        let sid = "codex-session-lww";
        db.execute(
            "INSERT INTO threads (id, title, name, cwd) VALUES (?1, 'First prompt', NULL, '/repo')",
            [sid],
        )
        .unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = super::test_state(dir.path());
        state.config.lock().unwrap().codex_desktop.codex_home =
            codex_home.to_string_lossy().into_owned();
        state.agents.apply_event(
            AgentKind::Codex,
            crate::agents::LifecycleEvent::TurnStart,
            sid,
            None,
            Some("/repo".into()),
            100,
        );

        with_title_files(dir.path(), || {
            let codex_cfg = state.config.lock().unwrap().codex_desktop.clone();

            // 1. Agent sets explicit title while threads.name is NULL -> baseline is None.
            let res = rt.block_on(super::handle_set_session_title(
                &state,
                "codex",
                sid,
                None,
                None,
                Some("Task 1"),
                None,
                false,
            ));
            assert!(res.contains("Task 1"));
            let entry = crate::agents::session_titles::get_entry(AgentKind::Codex, sid).unwrap();
            assert_eq!(entry.title, "Task 1");
            assert_eq!(entry.baseline_native_title, None);

            // 2. Async Codex auto-generated threads.title must NOT supersede Task 1.
            db.execute(
                "UPDATE threads SET title = 'Auto generated summary' WHERE id = ?1",
                [sid],
            )
            .unwrap();
            assert!(state
                .agents
                .reconcile_explicit_titles(&codex_cfg)
                .is_empty());
            assert_eq!(
                state
                    .agents
                    .cached_session_title(AgentKind::Codex, sid)
                    .as_deref(),
                Some("Task 1")
            );

            // 3. User manually renames in Codex (threads.name) -> supersedes Task 1 and clears store.
            db.execute(
                "UPDATE threads SET name = 'My Manual Title' WHERE id = ?1",
                [sid],
            )
            .unwrap();
            let superseded = state.agents.reconcile_explicit_titles(&codex_cfg);
            assert_eq!(
                superseded,
                vec![(AgentKind::Codex, sid.into(), "My Manual Title".into())]
            );
            assert_eq!(
                crate::agents::session_titles::get_entry(AgentKind::Codex, sid),
                None
            );
            assert_eq!(
                state
                    .agents
                    .cached_session_title(AgentKind::Codex, sid)
                    .as_deref(),
                Some("My Manual Title")
            );

            // 4. Agent switches to Task 2 -> snapshots baseline = Some("My Manual Title").
            let res = rt.block_on(super::handle_set_session_title(
                &state,
                "codex",
                sid,
                None,
                None,
                Some("Task 2"),
                None,
                false,
            ));
            assert!(res.contains("Task 2"));
            let entry = crate::agents::session_titles::get_entry(AgentKind::Codex, sid).unwrap();
            assert_eq!(entry.title, "Task 2");
            assert_eq!(
                entry.baseline_native_title.as_deref(),
                Some("My Manual Title")
            );
            // Unchanged manual title must NOT override Task 2.
            assert!(state
                .agents
                .reconcile_explicit_titles(&codex_cfg)
                .is_empty());

            // 5. User renames a second time -> supersedes Task 2.
            db.execute(
                "UPDATE threads SET name = 'My Second Manual Title' WHERE id = ?1",
                [sid],
            )
            .unwrap();
            let superseded = state.agents.reconcile_explicit_titles(&codex_cfg);
            assert_eq!(
                superseded,
                vec![(
                    AgentKind::Codex,
                    sid.into(),
                    "My Second Manual Title".into()
                )]
            );
        });
    }
}
