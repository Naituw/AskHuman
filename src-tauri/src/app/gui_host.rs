//! 统一 GUI 宿主进程的运行时（spec D2/D5/D10/D11）：单实例托盘图标 + 设置/历史/Agent 窗口。
//!
//! 由 `app::run_gui_host` 经 `app::launch(View::GuiHost)` 进入；本模块负责：
//! - 单实例 flock（`gui-host.lock`）+ macOS 活动策略（有图标时 accessory）。
//! - 自有 IPC 监听（`gui-host.sock`）：收 `OpenWindow` → 主线程聚焦/新建唯一窗口。
//! - daemon 客户端：一条**非保活**的 `TraySubscribe`（驱动图标/菜单），外加「有窗口时」一条
//!   普通连接给 daemon 续命（spec D5）。
//! - 配置监听：菜单栏模式 / 语言变化 → 重建菜单 + 装/卸登录项 + 切活动策略。
//! - 二进制换新：盘上二进制变化且无窗口时 re-exec / 交 launchd（spec D11）。

use crate::app::tray_menu::{Node, TrayMenu, AGENTS_MENU};
use crate::config::{AppConfig, DaemonLifecycleMode, MenuBarIconMode, WindowEffect};
use crate::daemon::lifecycle::{self, Fingerprint, LockGuard};
use crate::gui_host::{HostMsg, WindowKind};
use crate::i18n::{self, Lang};
use crate::ipc::{self, transport, ClientMsg, ServerMsg};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::Menu;
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Manager};
use tokio::io::BufReader;
use tokio::sync::Notify;

/// The fixed interjection behind "Ask Me Now". The daemon recognises the exact text (spec N2), so
/// the constant lives with the away engine.
const QUICK_ASK_INTERJECT: &str = crate::daemon::away::QUICK_ASK_TEXT;

/// 某 label 是否为宿主统一承载的窗口（用于窗口计数 / 续命判定）。
/// 插话 composer 窗口每 session 一个，label 动态（`interject-<hash>`），按前缀识别。
pub fn is_hosted_label(label: &str) -> bool {
    matches!(
        label,
        "settings" | "history" | "agents" | "todos" | "fork-task" | "setup"
    ) || label.starts_with("interject-")
}

// ===== 内嵌图标资源（三态；统一单色模板图）=====
//
// 三态图标由 `scripts/gen_tray_icons.py` 从设计稿 `icons/tray/source.png`
// 抠图生成：黑色像素=不透明，白色（如 "?"、月牙缺口）=透明。macOS 作为
// 模板图（系统按菜单栏明暗自动反色）；Linux / Windows 无原生 template 机制，
// 由宿主仅按系统面板/任务栏明暗（Windows 读取 SystemUsesLightTheme、Linux 识别
// GNOME 默认深色顶栏与 XDG Desktop Portal color-scheme，不与窗口主题 general.theme 耦合）
// 在加载时动态反相墨水为白色，确保在深色面板上高对比度显示。
mod icon_bytes {
    pub const IDLE: &[u8] = include_bytes!("../../icons/tray/tray-idle.png");
    pub const ACTIVE: &[u8] = include_bytes!("../../icons/tray/tray-active.png");
    pub const STOPPED: &[u8] = include_bytes!("../../icons/tray/tray-stopped.png");
    pub const IDLE_ATTENTION: &[u8] = include_bytes!("../../icons/tray/tray-idle-attention.png");
    pub const IDLE_PAUSED: &[u8] = include_bytes!("../../icons/tray/tray-idle-paused.png");
    /// Idle robot with a moon badge: away mode is on (`scripts/gen_tray_away_icon.py`).
    pub const IDLE_AWAY: &[u8] = include_bytes!("../../icons/tray/tray-idle-away.png");
    pub const STOPPED_ATTENTION: &[u8] =
        include_bytes!("../../icons/tray/tray-stopped-attention.png");
    /// 仅 macOS 把单色图当作模板图染色；其它平台原样显示。
    pub const TEMPLATE: bool = cfg!(target_os = "macos");
}

// ===== 单实例锁（进程级；re-exec 时显式释放）=====

static HOST_LOCK: OnceLock<Mutex<Option<LockGuard>>> = OnceLock::new();

fn host_lock_slot() -> &'static Mutex<Option<LockGuard>> {
    HOST_LOCK.get_or_init(|| Mutex::new(None))
}

/// 获取宿主单实例锁；成功返回 true（并持有锁至进程退出 / 显式释放）。
pub fn acquire_singleton() -> bool {
    match lifecycle::acquire_lock_at(&crate::paths::gui_host_lock()) {
        Ok(Some(g)) => {
            *host_lock_slot().lock().unwrap() = Some(g);
            true
        }
        _ => false,
    }
}

/// 释放单实例锁（仅二进制换新 re-exec 前调用，让新实例可抢锁）。
fn release_lock() {
    if let Ok(mut s) = host_lock_slot().lock() {
        *s = None;
    }
}

// ===== 宿主运行态（Tauri managed）=====

#[derive(Clone, Default)]
pub struct TrayData {
    pub version: String,
    pub uptime_secs: u64,
    pub active_requests: usize,
    pub im_connections: Vec<String>,
    pub draining: bool,
    pub agents_working: usize,
    pub agents_idle: usize,
    pub update_available: bool,
    pub update_latest: String,
    pub pending: bool,
    /// 在途请求摘要（托盘「待答」子菜单逐条列出）。
    pub pending_requests: Vec<ipc::PendingRequestInfo>,
    /// 活动 agent 摘要（托盘「Agent 状态」子菜单逐条列出，spec agent-interject D7）。
    pub agents: Vec<ipc::TrayAgentInfo>,
    /// Each channel's latest unrecovered fault (R7: a tray warning row that opens that channel's settings page).
    pub channel_issues: Vec<ipc::ChannelIssueInfo>,
    /// Away mode and per-session mute (icon moon badge, menu group, per-Agent toggles, capsule).
    pub away: Option<crate::daemon::away::AwaySnapshot>,
    /// Paired remote Mac peers for the tray Macs submenu and cross-Mac actions.
    pub mac_peers: Vec<ipc::TrayMacPeerInfo>,
    /// True when the active Popup Host was kept across a live update (older binary).
    pub popup_host_adopted: bool,
    /// True when the active Popup Host supports lossless draft-preserving reload.
    pub popup_host_reloadable: bool,
    pub inbox_pinned: bool,
}

impl TrayData {
    /// Whether the global away switch is on.
    fn away_on(&self) -> bool {
        self.away.as_ref().is_some_and(|away| away.is_away())
    }

    fn paused(&self) -> bool {
        self.away.as_ref().is_some_and(|away| away.is_paused())
    }

    /// Whether this Mac's menu bar should keep reminding of away mode: its own switch, or the
    /// switch of any paired Mac (an offline one keeps the state it was last heard in, so a Mac
    /// that was left away and then went offline still counts).
    fn any_away(&self) -> bool {
        self.away_on() || self.mac_peers.iter().any(|m| m.away)
    }
}

/// The tray's way out of away mode, worded by what it reaches: this Mac when its own switch is
/// on, plus every other Mac that is away and online. `None` when there is nothing to end here
/// (an away Mac that is offline cannot be ended; its status row stays instead).
fn away_end_label(data: &TrayData, lang: Lang) -> Option<String> {
    let local = data.away_on();
    let remote: Vec<&str> = data
        .mac_peers
        .iter()
        .filter(|m| m.away && m.online)
        .map(|m| m.name.as_str())
        .collect();
    if !local && remote.is_empty() {
        return None;
    }
    if remote.is_empty() {
        return Some(i18n::tr(lang, "tray.awayEnd").to_string());
    }
    let mut names: Vec<String> = Vec::new();
    if local {
        names.push(i18n::tr(lang, "tray.awayThisMac").to_string());
    }
    names.extend(remote.iter().map(|name| name.to_string()));
    let scope = if names.len() <= 3 {
        names.join(" + ")
    } else {
        i18n::tr(lang, "tray.awayManyMacs").replace("{n}", &names.len().to_string())
    };
    Some(i18n::tr(lang, "tray.awayEndScoped").replace("{scope}", &scope))
}

/// One status row for a paired Mac whose away switch is on: how long it has been on, or that the
/// Mac is offline and so cannot be ended from here.
fn away_mac_row(peer: &ipc::TrayMacPeerInfo, lang: Lang) -> String {
    let key = if peer.online {
        "tray.awayMacStatus"
    } else {
        "tray.awayMacOffline"
    };
    let text = i18n::tr(lang, key).replace("{name}", &peer.name);
    match peer.away_since_ms {
        Some(since) => text.replace("{d}", &fmt_away_for(since, lang)),
        // A daemon that predates the field does not say since when.
        None => text.replace(" · {d}", ""),
    }
}

/// What an away operation on several Macs left undone, one entry per Mac (named the way the
/// Macs submenu names them).
fn away_issues(
    results: &std::collections::BTreeMap<String, ipc::AwayResult>,
    peers: &[ipc::TrayMacPeerInfo],
    lang: Lang,
) -> Vec<String> {
    let name_of = |id: &str| -> String {
        if id == "local" {
            return i18n::tr(lang, "tray.awayThisMac").to_string();
        }
        peers
            .iter()
            .find(|p| p.host_id == id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    };
    results
        .iter()
        .filter_map(|(id, result)| match result {
            ipc::AwayResult::Applied(_) => None,
            ipc::AwayResult::Offline => {
                Some(i18n::tr(lang, "tray.awayUnreached").replace("{name}", &name_of(id)))
            }
            ipc::AwayResult::Failed(error) => Some(format!("{}: {error}", name_of(id))),
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum UpdateActionState {
    #[default]
    Idle,
    Checking,
    Current,
    Found(String),
    CheckFailed(String),
    Applying,
    ApplyFailed(String),
    RestartFailed(String),
}

impl UpdateActionState {
    fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Applying)
    }
}

fn cached_update_available(state: &crate::update::state::UpdateState, current: &str) -> bool {
    !state.latest_version.is_empty()
        && crate::update::compare_versions(&state.latest_version, current) > 0
        && !state
            .dismissed_versions
            .iter()
            .any(|version| version == &state.latest_version)
}

fn merge_update_status(
    daemon_available: bool,
    daemon_latest: String,
    daemon_pending: bool,
    persisted: &crate::update::state::UpdateState,
    current: &str,
) -> (bool, String, bool) {
    let persisted_wins = !persisted.latest_version.is_empty()
        && (daemon_latest.is_empty()
            || crate::update::compare_versions(&persisted.latest_version, &daemon_latest) >= 0);
    let (mut available, latest) = if persisted_wins {
        (
            cached_update_available(persisted, current),
            persisted.latest_version.clone(),
        )
    } else {
        (
            daemon_available && crate::update::compare_versions(&daemon_latest, current) > 0,
            daemon_latest,
        )
    };
    let pending = daemon_pending || persisted.pending;
    if pending {
        available = false;
    }
    (available, latest, pending)
}

/// Seed the daemon-independent part of the tray from the persisted update check.
fn initial_tray_data() -> TrayData {
    let update = crate::update::state::load();
    let (update_available, update_latest, pending) = merge_update_status(
        false,
        String::new(),
        false,
        &update,
        &crate::update::current_version(),
    );
    TrayData {
        update_available,
        update_latest,
        pending,
        ..TrayData::default()
    }
}

fn apply_checked_update(data: &mut TrayData, info: &crate::update::UpdateInfo) {
    data.update_latest = info.latest_version.clone();
    data.update_available = info.available && !data.pending;
}

/// Immediately synchronize a Settings or tray check into the long-lived GUI Host. Disk state is
/// still authoritative; this closes the gap while the daemon is stopped or before its next frame.
pub(crate) fn sync_checked_update(
    app: &AppHandle,
    info: &crate::update::UpdateInfo,
    show_feedback: bool,
) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    apply_checked_update(&mut state.data.lock().unwrap(), info);
    if show_feedback {
        *state.update_action.lock().unwrap() = if info.available {
            UpdateActionState::Found(info.latest_version.clone())
        } else {
            UpdateActionState::Current
        };
    }
    refresh_on_main(app);
}

pub(crate) fn sync_update_check_error(app: &AppHandle, error: &str) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    *state.update_action.lock().unwrap() =
        UpdateActionState::CheckFailed(compact_update_error(error));
    refresh_on_main(app);
}

/// Local facts that require filesystem, platform or Agent CLI probes. The first complete
/// snapshot is published as a unit so an unknown decision never appears as a setup prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrayHostSnapshot {
    integration_updates: Vec<String>,
    lifecycle_any_installed: bool,
    setup_pending: bool,
    local_task_launcher: bool,
    // Eligibility also determines which manual installation route the menu must offer.
    update_apply_mode: crate::update::UpdateApplyMode,
    handoff_failed: bool,
    dark_tray: bool,
    binary_stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayStatus {
    Unknown,
    Running,
    Stopped,
}

enum TrayProbe {
    Full,
    IntegrationChanged,
    Reconnected,
    Binary,
    Restart,
}

#[derive(Default)]
struct TrayProbeBatch {
    full: bool,
    integration_changed: bool,
    reconnected: bool,
    restart: bool,
}

impl TrayProbeBatch {
    fn collect(requests: impl Iterator<Item = TrayProbe>) -> Self {
        let mut batch = Self::default();
        for request in requests {
            match request {
                TrayProbe::Full => batch.full = true,
                TrayProbe::IntegrationChanged => batch.integration_changed = true,
                TrayProbe::Reconnected => batch.reconnected = true,
                TrayProbe::Binary => {}
                TrayProbe::Restart => batch.restart = true,
            }
        }
        batch
    }

    fn needs_full_probe(&self) -> bool {
        self.full || self.integration_changed || self.reconnected
    }

    fn notify_setup(&self, pending_changed: bool) -> bool {
        // A previous in-flight probe may already have observed the mutation. Only reconnects
        // rely on a difference, and a refresh from the other host must never echo by itself.
        self.integration_changed || (self.reconnected && pending_changed)
    }
}

pub struct HostState {
    config: Mutex<Arc<AppConfig>>,
    snapshot: Mutex<Option<TrayHostSnapshot>>,
    tray_supported: bool,
    probes: mpsc::Sender<TrayProbe>,
    login_items: mpsc::Sender<LoginJob>,
    pub lang: Mutex<Lang>,
    pub data: Mutex<TrayData>,
    /// What the away-mode capsule window shows right now (`away_capsule::sync` keeps it current).
    pub capsule: Mutex<crate::app::away_capsule::CapsuleState>,
    /// GUI Host owns menu-triggered update feedback even while daemon is down.
    update_action: Mutex<UpdateActionState>,
    pub daemon_up: AtomicBool,
    pub windows_open: AtomicUsize,
    /// Background jobs that started in a window and must outlive it (see [`hold_while`]); the Host
    /// does not exit while any is running.
    pub holds: AtomicUsize,
    /// 是否曾经打开过窗口（off/active 模式退出判定用，避免开窗前误退）。
    pub ever_open: AtomicBool,
    /// 启动宽限是否已过（覆盖「OpenWindow 始终未到达」的兜底退出）。
    pub grace_over: AtomicBool,
    /// 持久托盘菜单（**长期持有同一个** `Menu` 对象 + 影子树）：刷新时按 `key` 做 diff，只就地改条目
    /// 文字 / 可用性，结构变化才最小增删——绝不整段重建或 `set_menu` 换对象（spec 菜单稳定性）。
    pub tray_menu: Mutex<Option<TrayMenu>>,
    /// 上次渲染的「菜单/图标内容签名」：与本次相同则整次刷新直接跳过（连 diff 都不做）——
    /// daemon 持续停止时内容不变 → 不触碰菜单 → 展开的菜单不会被挤掉。
    pub menu_sig: Mutex<Option<String>>,
    /// 窗口期续命连接的停止信号（持有即有续命连接在）。
    pub keepalive: Mutex<Option<Arc<Notify>>>,
    /// Agent 状态订阅的停止信号（与 agent 窗口绑定）：开窗（前端就绪）时重启、关窗时停。
    /// 长命宿主下若复用旧订阅，daemon 不会重推首帧 → 窗口首屏长时间 Loading，故每次开窗都重启。
    pub agents_sub: Mutex<Option<Arc<Notify>>>,
    startup_fp: OnceLock<Fingerprint>,
    /// Stable on-disk launch path captured before self-update replaces the running inode.
    pub executable_path: PathBuf,
    /// Hosted auxiliary windows currently pinned to the floating popup level so they can be
    /// restored to the normal window level once no floating popup remains.
    pinned_windows: Mutex<PinnedWindows>,
    /// Set once the initial `start_status_subscription` probe either receives its first
    /// `TrayState` frame or observes that the daemon is unavailable.
    first_status_done: AtomicBool,
    first_status_notify: Notify,
}

#[derive(Default)]
struct PinnedWindows {
    labels: std::collections::HashSet<String>,
}

impl PinnedWindows {
    fn set(&mut self, label: &str, pinned: bool) {
        if pinned {
            self.labels.insert(label.to_string());
        } else {
            self.labels.remove(label);
        }
    }

    fn retain_open(&mut self, open_labels: &std::collections::HashSet<String>) {
        self.labels.retain(|l| open_labels.contains(l));
    }

    fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    fn drain_if_unpinned(&mut self, should_pin: bool) -> Vec<String> {
        if should_pin || self.labels.is_empty() {
            return Vec::new();
        }
        self.labels.drain().collect()
    }
}

impl HostState {
    fn new(
        config: &AppConfig,
        probes: mpsc::Sender<TrayProbe>,
        login_items: mpsc::Sender<LoginJob>,
    ) -> Self {
        Self {
            config: Mutex::new(Arc::new(config.clone())),
            snapshot: Mutex::new(None),
            tray_supported: tray_supported(),
            probes,
            login_items,
            lang: Mutex::new(Lang::resolve(&config.general.language)),
            data: Mutex::new(TrayData::default()),
            capsule: Mutex::new(Default::default()),
            update_action: Mutex::new(UpdateActionState::Idle),
            daemon_up: AtomicBool::new(false),
            windows_open: AtomicUsize::new(0),
            holds: AtomicUsize::new(0),
            ever_open: AtomicBool::new(false),
            grace_over: AtomicBool::new(false),
            tray_menu: Mutex::new(None),
            menu_sig: Mutex::new(None),
            keepalive: Mutex::new(None),
            agents_sub: Mutex::new(None),
            startup_fp: OnceLock::new(),
            executable_path: crate::executable::launch_path().unwrap_or_default(),
            pinned_windows: Mutex::new(PinnedWindows::default()),
            first_status_done: AtomicBool::new(false),
            first_status_notify: Notify::new(),
        }
    }

    fn tray_status(&self) -> TrayStatus {
        if !self.first_status_done.load(Ordering::Acquire) {
            TrayStatus::Unknown
        } else if self.daemon_up_now() {
            TrayStatus::Running
        } else {
            TrayStatus::Stopped
        }
    }

    pub(super) fn config(&self) -> Arc<AppConfig> {
        self.config.lock().unwrap().clone()
    }
    pub(crate) fn mode(&self) -> MenuBarIconMode {
        self.config().general.menu_bar_icon
    }
    pub(crate) fn away_config(&self) -> crate::config::AwayConfig {
        self.config().general.away.clone()
    }
    fn probe(&self, request: TrayProbe) {
        if self.probes.send(request).is_err() {
            eprintln!("[gui-host] tray worker stopped");
        }
    }
    pub(crate) fn daemon_up_now(&self) -> bool {
        self.daemon_up.load(Ordering::SeqCst)
    }
    fn lang(&self) -> Lang {
        *self.lang.lock().unwrap()
    }
}

/// 当前平台是否支持托盘（macOS 恒真；Linux 需图形会话）。
pub(crate) fn tray_supported() -> bool {
    crate::display::local()
}

// ===== 入口：在 launch() 的 setup 中调用 =====

/// 在 Tauri setup（主线程）中初始化宿主：活动策略 + 托盘 + IPC + daemon 客户端 + 配置监听。
pub fn setup(app: &mut tauri::App, config: &AppConfig) -> tauri::Result<()> {
    let mode = config.general.menu_bar_icon;
    let (probes, requests) = mpsc::channel();
    let (login_items, jobs) = mpsc::channel();

    let _ = HOST_APP.set(app.handle().clone());
    app.manage(HostState::new(config, probes, login_items));

    let handle = app.handle().clone();
    start_ipc_listener(handle.clone());
    start_status_subscription(handle.clone());
    start_tray_worker(handle.clone(), requests);
    let login_host = handle.clone();
    start_login_worker(jobs, move |change| apply_login_item(&login_host, change));
    if mode == MenuBarIconMode::Always {
        queue_login_item(&handle.state::<HostState>(), LoginChange::Startup);
    }

    tauri::async_runtime::spawn_blocking(|| {
        let _ = crate::integrations::inbox_launcher::reconcile_from_config();
    });
    #[cfg(target_os = "macos")]
    let persistent = config.general.new_window_design;
    // 初始活动策略（macOS）：有图标 → accessory（不占 Dock/Cmd-Tab）；off → regular（窗口正常入坞）。
    #[cfg(target_os = "macos")]
    {
        let policy = if mode == MenuBarIconMode::Off && !persistent {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        crate::macos_dock_icon::configure_initial_policy(app, policy);
    }

    start_config_watch(handle.clone());
    watch_setup_changes(handle.clone());
    super::session_marks_watch::start(handle.clone());
    super::agent_refs_watch::start(handle.clone());
    crate::preferences_sync::watch_settings(handle.clone());
    start_binary_watch(handle.clone());
    crate::app::away_capsule::start_welcome_watch(&handle);

    // 启动宽限：12s 后标记并复核退出（覆盖 OpenWindow 始终未到达的极端情况）。
    let h = handle.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        if let Some(state) = h.try_state::<HostState>() {
            state.grace_over.store(true, Ordering::SeqCst);
        }
        evaluate_exit(&h);
    });

    Ok(())
}

/// macOS 活动策略：有图标（菜单栏 app）→ accessory（不占 Dock/Cmd-Tab）；off → regular（窗口正常入坞）。
fn apply_activation_policy(app: &AppHandle, mode: MenuBarIconMode, persistent: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if mode == MenuBarIconMode::Off && !persistent {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        crate::macos_dock_icon::set_activation_policy(app, policy);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, mode, persistent);
    }
}

// ===== 托盘图标 / 菜单 =====

/// Invert monochrome tray icon ink (black -> white) while preserving alpha transparency
/// and anti-aliasing for dark panels on platforms without native template icon support.
#[cfg(any(not(target_os = "macos"), test))]
fn invert_tray_icon_ink(image: Image<'static>) -> Image<'static> {
    let width = image.width();
    let height = image.height();
    let mut rgba = image.rgba().to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if pixel[3] > 0 {
            pixel[0] = 255 - pixel[0];
            pixel[1] = 255 - pixel[1];
            pixel[2] = 255 - pixel[2];
        }
    }
    Image::new_owned(rgba, width, height)
}

#[cfg(any(target_os = "windows", test))]
const fn parse_windows_light_theme_dword(dword: u32) -> bool {
    dword == 0
}

/// Read the Windows shell/taskbar theme (`SystemUsesLightTheme`) rather than the application
/// theme (`AppsUseLightTheme` used by `dark_light::detect()`), since the notification area sits
/// on the Windows taskbar and the two modes can be configured independently under Custom color mode.
#[cfg(target_os = "windows")]
fn windows_taskbar_is_dark() -> Option<bool> {
    use std::ptr;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    };

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let mut key: HKEY = ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let key = Key(key);
    let name = wide("SystemUsesLightTheme");
    let mut kind: u32 = 0;
    let mut data: u32 = 0;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            ptr::null(),
            &mut kind,
            (&mut data as *mut u32).cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS || kind != REG_DWORD || bytes != std::mem::size_of::<u32>() as u32 {
        return None;
    }
    Some(parse_windows_light_theme_dword(data))
}

/// Standard GNOME Shell (`GNOME`, `ubuntu:GNOME`, `pop:GNOME`) renders a dark top bar by default
/// even when the user's color-scheme preference is default/light. Exclude classic/flashback/budgie
/// sessions whose panels follow the light theme or independent styling.
#[cfg(any(target_os = "linux", test))]
fn is_gnome_dark_top_bar_env(
    xdg_current_desktop: Option<&str>,
    xdg_session_desktop: Option<&str>,
) -> bool {
    let tokens = || {
        xdg_current_desktop
            .into_iter()
            .chain(xdg_session_desktop)
            .flat_map(|v| v.split(':'))
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if tokens().any(|part| {
        part.eq_ignore_ascii_case("gnome-classic")
            || part.eq_ignore_ascii_case("gnome-flashback")
            || part.eq_ignore_ascii_case("budgie")
    }) {
        return false;
    }
    tokens().any(|part| part.eq_ignore_ascii_case("gnome"))
}

/// Whether non-macOS tray icons should render dark-appearance (light/white ink) artwork.
/// Follows only the OS panel/taskbar appearance (never AskHuman's own `general.theme` window setting).
/// macOS uses template images natively (`icon_as_template(true)`), so this returns `false` there.
fn is_dark_tray() -> bool {
    #[cfg(target_os = "macos")]
    {
        false
    }
    #[cfg(target_os = "windows")]
    {
        windows_taskbar_is_dark()
            .unwrap_or_else(|| matches!(dark_light::detect(), Ok(dark_light::Mode::Dark)))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        #[cfg(target_os = "linux")]
        if is_gnome_dark_top_bar_env(
            std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
            std::env::var("XDG_SESSION_DESKTOP").ok().as_deref(),
        ) {
            return true;
        }
        matches!(dark_light::detect(), Ok(dark_light::Mode::Dark))
    }
}

fn decode_icon(bytes: &'static [u8], dark: bool) -> Option<Image<'static>> {
    let image = Image::from_bytes(bytes).ok()?;
    #[cfg(target_os = "windows")]
    let image = compact_windows_tray_icon(image);

    #[cfg(not(target_os = "macos"))]
    let image = if dark {
        invert_tray_icon_ink(image)
    } else {
        image
    };

    #[cfg(target_os = "macos")]
    let _ = dark;

    Some(image)
}

/// Trim transparent pixels and place the result on a square canvas with a one-pixel safety edge.
/// Windows scales the whole source canvas into the notification area, so the macOS-oriented 4:3
/// artwork otherwise appears visibly smaller than neighboring tray icons.
#[cfg(any(target_os = "windows", test))]
fn compact_windows_tray_icon(image: Image<'static>) -> Image<'static> {
    const PADDING: u32 = 1;

    let width = image.width();
    let height = image.height();
    let rgba = image.rgba();
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;

    for y in 0..height {
        for x in 0..width {
            let alpha = rgba[((y * width + x) * 4 + 3) as usize];
            if alpha == 0 {
                continue;
            }
            found = true;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }

    if !found {
        return image;
    }

    let content_width = max_x - min_x + 1;
    let content_height = max_y - min_y + 1;
    let side = content_width.max(content_height) + PADDING * 2;
    let target_x = (side - content_width) / 2;
    let target_y = (side - content_height) / 2;
    let mut compact = vec![0; (side * side * 4) as usize];

    for row in 0..content_height {
        let source_start = (((min_y + row) * width + min_x) * 4) as usize;
        let source_end = source_start + (content_width * 4) as usize;
        let target_start = (((target_y + row) * side + target_x) * 4) as usize;
        compact[target_start..target_start + (content_width * 4) as usize]
            .copy_from_slice(&rgba[source_start..source_end]);
    }

    Image::new_owned(compact, side, side)
}

fn icon_source(
    daemon_up: bool,
    active_requests: usize,
    integration_attention: bool,
    away: bool,
    paused: bool,
) -> &'static [u8] {
    match (daemon_up, active_requests > 0, away, integration_attention) {
        (false, _, _, true) => icon_bytes::STOPPED_ATTENTION,
        (false, _, _, false) => icon_bytes::STOPPED,
        // Pending replies take priority over everything else, the "?" included (special-replies D24).
        (true, true, _, _) => icon_bytes::ACTIVE,
        (true, false, _, _) if paused => icon_bytes::IDLE_PAUSED,
        // Away mode is a state the user chose and must not forget, so it outranks the
        // lower-severity integration reminder (which stays in the menu).
        (true, false, true, _) => icon_bytes::IDLE_AWAY,
        (true, false, false, true) => icon_bytes::IDLE_ATTENTION,
        (true, false, false, false) => icon_bytes::IDLE,
    }
}

fn icon_for(
    daemon_up: bool,
    active_requests: usize,
    integration_attention: bool,
    away: bool,
    paused: bool,
    dark: bool,
) -> Option<Image<'static>> {
    decode_icon(
        icon_source(
            daemon_up,
            active_requests,
            integration_attention,
            away,
            paused,
        ),
        dark,
    )
}

const TRAY_ID: &str = "askhuman-tray";

/// Create the tray with its final icon. Only called by the main-thread renderer.
fn create_tray(
    app: &AppHandle,
    icon: Option<Image<'static>>,
) -> tauri::Result<(TrayIcon, TrayMenu)> {
    // 建一个空菜单挂上托盘并长期持有；条目交给 refresh_tray 经 diff 填充（之后只就地改 / 最小增删）。
    let menu = Menu::new(app)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon_as_template(icon_bytes::TEMPLATE)
        .menu(&menu)
        .show_menu_on_left_click(true);
    if let Some(img) = icon {
        builder = builder.icon(img);
    }
    let tray = builder.build(app)?;
    let tray_menu = TrayMenu::new(app.clone(), menu);
    #[cfg(target_os = "macos")]
    {
        let app = app.clone();
        tray_menu.observe_tracking(&tray, move || {
            let app = app.clone();
            // AppKit forbids structural changes inside menuDidClose, and Tauri runs
            // run_on_main_thread synchronously when called from the main thread.
            tauri::async_runtime::spawn(async move {
                let host = app.clone();
                if let Err(error) = app.run_on_main_thread(move || {
                    if let Some(state) = host.try_state::<HostState>() {
                        *state.menu_sig.lock().unwrap() = None;
                        refresh_tray(&host);
                    }
                }) {
                    eprintln!("[gui-host] dispatch menu close refresh: {error}");
                }
            });
        })?;
        tray.with_inner_tray_icon(|inner| {
            if let Some(item) = inner.ns_status_item() {
                // SAFETY: called on the main thread while the NSStatusItem is live.
                unsafe {
                    ah_tray_status_register(objc2::rc::Retained::as_ptr(&item).cast());
                }
            }
        })?;
    }
    Ok((tray, tray_menu))
}

/// Render only cached facts. All native tray and menu operations run on the main thread.
pub fn refresh_tray(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    if state.mode() == MenuBarIconMode::Off || !state.tray_supported {
        return;
    }
    // The local menu is useful even if the daemon accepts a subscription but never replies.
    let Some(snapshot) = state.snapshot.lock().unwrap().clone() else {
        return;
    };
    let status = state.tray_status();
    let up = status == TrayStatus::Running;
    let data = state.data.lock().unwrap().clone();
    let update_action = state.update_action.lock().unwrap().clone();
    let lang = state.lang();
    let persistent = state.config().general.new_window_design;
    let mut sig = menu_signature(status, lang, &data, &snapshot, &update_action);
    if persistent {
        sig.push_str("|inbox");
    }
    if state.menu_sig.lock().unwrap().as_deref() == Some(sig.as_str()) {
        return;
    }
    let attention = !snapshot.integration_updates.is_empty();
    let icon = || {
        icon_for(
            status != TrayStatus::Stopped,
            data.active_requests,
            attention,
            up && data.any_away(),
            up && data.paused(),
            snapshot.dark_tray,
        )
    };
    // Tauri owns the registered icon. Take the mutable menu out of its slot so no mutex
    // spans native calls, including callbacks that can reenter the main loop.
    let (tray, mut menu, creating) = if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let Some(menu) = state.tray_menu.lock().unwrap().take() else {
            return;
        };
        (tray, menu, false)
    } else {
        match create_tray(app, icon()) {
            Ok((tray, menu)) => (tray, menu, true),
            Err(error) => {
                // The builder registers the icon before the tracking observer is installed.
                drop(app.remove_tray_by_id(TRAY_ID));
                eprintln!("[gui-host] create tray: {error}");
                return;
            }
        }
    };
    let mut specs = build_specs(status, lang, &data, &snapshot, &update_action);
    if persistent {
        let title = match lang {
            Lang::Zh => "打开 AskHuman",
            Lang::En => "Open AskHuman",
        };
        specs.insert(0, super::tray_menu::Node::item("open_inbox", title, true));
    }
    let tracking = menu.is_tracking();
    if tracking {
        menu.append_agents(specs);
    } else {
        menu.apply(specs);
    }
    *state.tray_menu.lock().unwrap() = Some(menu);
    if tracking {
        // The close callback invalidates this signature before applying the full snapshot.
        *state.menu_sig.lock().unwrap() = Some(sig);
        return;
    }

    if !creating {
        if let Some(img) = icon() {
            if let Err(error) = tray
                .set_icon(Some(img))
                .and_then(|_| tray.set_icon_as_template(icon_bytes::TEMPLATE))
            {
                eprintln!("[gui-host] set tray icon: {error}");
            }
        }
    }
    let mut tip = match status {
        TrayStatus::Unknown => "AskHuman",
        TrayStatus::Running => i18n::tr(lang, "tray.tooltipRunning"),
        TrayStatus::Stopped => i18n::tr(lang, "tray.tooltipStopped"),
    }
    .to_string();
    if up && data.paused() {
        tip.push_str(" · ");
        tip.push_str(i18n::tr(lang, "tray.paused"));
    } else if up && data.any_away() {
        tip.push_str(" · ");
        tip.push_str(i18n::tr(lang, "tray.awayTooltip"));
    }
    if attention {
        tip.push_str(" · ");
        tip.push_str(i18n::tr(lang, "tray.integrationUpdatesTooltip"));
    }
    if let Err(error) = tray.set_tooltip(Some(&tip)) {
        eprintln!("[gui-host] set tray tooltip: {error}");
    }

    *state.menu_sig.lock().unwrap() = Some(sig);
}

/// 决定菜单/图标渲染结果的全部输入拼成的签名：与上次相同即「整次跳过」（菜单已是正确状态，连 diff 都省，
/// 确保展开的菜单纹丝不动）；不同才进入 diff。**必须覆盖 `build_specs` 与图标/tooltip 的每个输入**，
/// 否则真变化会被误跳过。uptime 取分钟级文案，避免秒级微变把每次推送都判为「有变化」。
fn menu_signature(
    status: TrayStatus,
    lang: Lang,
    data: &TrayData,
    snapshot: &TrayHostSnapshot,
    update_action: &UpdateActionState,
) -> String {
    // 待答子菜单内容（id+预览+来源 Mac）也入签名：列表/预览/改名变化即触发 diff。
    let pending: String = data
        .pending_requests
        .iter()
        .map(|p| {
            format!(
                "{}={}@{}:{}",
                p.id,
                p.preview,
                p.host_id.as_deref().unwrap_or(""),
                p.host_name.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    // 关联 Mac 状态也入签名（含稳定 hostId、名称、在线态、暂停态与离开态）。
    // An away Mac's row tells how long it has been away, to the minute, so that text is part of it.
    let macs: String = data
        .mac_peers
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{}:{}:{}:{}:{}",
                m.host_id,
                m.name,
                m.online as u8,
                m.receive_paused as u8,
                m.mute_all as u8,
                m.away as u8,
                m.away_since_ms
                    .map(|since| fmt_away_for(since, lang))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    // 渠道故障（R7）也入签名：渠道 / 文案 / 分钟级时间变化即触发 diff。
    let issues: String = data
        .channel_issues
        .iter()
        .map(|i| format!("{}={}@{}", i.channel, i.message, fmt_ago(i.at_ms, lang)))
        .collect::<Vec<_>>()
        .join(";");
    // Include Agent identity, lineage, state, and action capabilities so every visible menu change
    // triggers a diff refresh.
    let agents: String = data
        .agents
        .iter()
        .map(|a| {
            format!(
                "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
                a.session_id,
                a.seq,
                a.kind,
                a.title,
                a.forked_from_seq.unwrap_or_default(),
                a.project_name,
                a.state,
                tray_allows_send(a) as u8,
                a.pending_interject as u8,
                a.focusable as u8,
                a.forkable as u8,
                a.mode.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    // The away group shows how long away mode has been on, to the minute.
    let away = data
        .away
        .as_ref()
        .and_then(|a| a.global.as_ref())
        .map(|g| format!("{}:{}", g.mute_all, fmt_away_for(g.since_ms, lang)))
        .unwrap_or_default();
    format!(
        "{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{:?}|{}|{}|{}|{}",
        lang,
        status,
        data.version,
        fmt_uptime(data.uptime_secs),
        data.draining as u8,
        data.active_requests,
        data.agents_working,
        data.agents_idle,
        data.im_connections.join(","),
        data.update_available as u8,
        // Available / pending rows both name the target version. Ignore the cached remote value
        // only when neither row is visible, avoiding irrelevant menu refreshes.
        if data.update_available || data.pending {
            data.update_latest.as_str()
        } else {
            ""
        },
        data.pending as u8,
        pending,
        agents,
        issues,
        snapshot,
        update_action,
        away,
        macs,
        data.popup_host_adopted as u8,
        data.popup_host_reloadable as u8,
    )
}

fn detect_integration_updates() -> Vec<String> {
    use crate::integrations::agent_rules::AgentTarget;

    [
        ("cursor", AgentTarget::Cursor),
        ("claude", AgentTarget::ClaudeCode),
        ("codex", AgentTarget::Codex),
        ("grok", AgentTarget::Grok),
        ("pi", AgentTarget::Pi),
        ("dsh", AgentTarget::Dsh),
    ]
    .into_iter()
    .filter(|&(_, target)| crate::integrations::agent_mode::needs_update(target))
    .map(|(id, _)| id.to_string())
    .collect()
}

/// A single writer serializes slow probes and coalesces bursts of file and config changes.
/// The worker never holds a host lock during a probe or a main-thread dispatch.
fn start_tray_worker(app: AppHandle, requests: mpsc::Receiver<TrayProbe>) {
    std::thread::spawn(move || {
        let state = app.state::<HostState>();
        // Capture the mapped image before the slower integration checks. The launch path may
        // already point at its replacement.
        state.startup_fp.get_or_init(lifecycle::current_fingerprint);
        let mut next = TrayProbe::Full;
        loop {
            let batch = TrayProbeBatch::collect(std::iter::once(next).chain(requests.try_iter()));
            if batch.needs_full_probe() {
                let changed = sync_integration_updates(&app, &state);
                if batch.notify_setup(changed) {
                    emit_setup_status_changed(&app);
                }
            } else {
                update_binary_stale(&app, &state);
            }
            maybe_refresh_binary(&app, &state, batch.restart);
            let Ok(request) = requests.recv() else { break };
            next = request;
        }
    });
}

pub(crate) fn refresh_integration_updates(app: &AppHandle) {
    if let Some(state) = app.try_state::<HostState>() {
        state.probe(TrayProbe::IntegrationChanged);
    } else {
        emit_setup_status_changed(app);
    }
}

/// Publish the worker's full snapshot and report a change to the setup question.
fn sync_integration_updates(app: &AppHandle, state: &HostState) -> bool {
    let mut snapshot = TrayHostSnapshot {
        integration_updates: detect_integration_updates(),
        lifecycle_any_installed: crate::integrations::agent_lifecycle::any_installed(),
        setup_pending: !crate::onboarding::state::agents_decided(),
        local_task_launcher: crate::integrations::agent_start::has_launcher(
            state.config().agent_tasks.terminal,
        ),
        update_apply_mode: crate::update::apply_mode(),
        ..Default::default()
    };
    snapshot.refresh_platform(state);
    let pending = snapshot.setup_pending;
    let previous = state.snapshot.lock().unwrap().replace(snapshot);
    refresh_on_main(app);
    previous.is_none_or(|old| old.setup_pending != pending)
}

/// The wizard recorded a decision (skip / finish): settle the tray entry and tell every window.
pub(crate) fn refresh_setup_state(app: &AppHandle) {
    if let Some(state) = app.try_state::<HostState>() {
        state.probe(TrayProbe::Full);
    }
    emit_setup_status_changed(app);
}

// Tauri events stay in one process. Each host watches only the other host's
// signal. The files carry no settings and a receiver never echoes a change.
struct SetupSignals {
    publish: &'static str,
    watch: &'static str,
}

impl SetupSignals {
    fn for_host(gui_host: bool) -> Self {
        const GUI: &str = "setup-gui.changed";
        const POPUP: &str = "setup-popup.changed";
        if gui_host {
            Self {
                publish: GUI,
                watch: POPUP,
            }
        } else {
            Self {
                publish: POPUP,
                watch: GUI,
            }
        }
    }

    fn notify(&self, dir: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(self.publish), b"\n")
    }
}

fn emit_setup_status_changed(app: &AppHandle) {
    emit_local_setup_status(app);
    let signals = SetupSignals::for_host(app.try_state::<HostState>().is_some());
    if let Err(error) = signals.notify(&crate::paths::state_dir()) {
        eprintln!("[setup] notify other host: {error}");
    }
}

fn emit_local_setup_status(app: &AppHandle) {
    use tauri::Emitter;
    if let Err(error) = app.emit("setup-status-changed", ()) {
        eprintln!("[setup] notify local windows: {error}");
    }
}

pub(super) fn watch_setup_changes(app: AppHandle) {
    let gui_host = app.try_state::<HostState>().is_some();
    tauri::async_runtime::spawn(async move {
        let mut changes = crate::daemon::config_watch::spawn_file(
            crate::paths::state_dir(),
            SetupSignals::for_host(gui_host).watch,
        );
        while changes.recv().await.is_some() {
            if gui_host {
                app.state::<HostState>().probe(TrayProbe::Full);
            }
            emit_local_setup_status(&app);
        }
    });
}

fn integration_agent_label(id: &str) -> &str {
    match id {
        "cursor" => "Cursor",
        "claude" => "Claude Code",
        "codex" => "Codex",
        "grok" => "Grok",
        "pi" => "Pi",
        "dsh" => "DeepSeek Harness",
        other => other,
    }
}

fn integration_updates_text(updates: &[String], lang: Lang) -> String {
    if updates.len() == 1 {
        return i18n::tr(lang, "tray.integrationUpdateOne")
            .replace("{agent}", integration_agent_label(&updates[0]));
    }
    i18n::tr(lang, "tray.integrationUpdateMany").replace("{count}", &updates.len().to_string())
}

/// 分钟级「多久之前」文案（托盘渠道故障行用；分钟级粒度避免秒级微变触发菜单刷新）。
fn fmt_ago(at_ms: u64, lang: Lang) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mins = now.saturating_sub(at_ms) / 60_000;
    if mins < 1 {
        i18n::tr(lang, "tray.justNow").to_string()
    } else if mins < 60 {
        i18n::tr(lang, "tray.minutesAgo").replace("{n}", &mins.to_string())
    } else {
        i18n::tr(lang, "tray.hoursAgo").replace("{n}", &(mins / 60).to_string())
    }
}

fn fmt_uptime(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{}s", secs)
    }
}

/// How long away mode has been on, to the minute (the tray status row; minute granularity keeps
/// the menu from refreshing every second).
fn fmt_away_for(since_ms: u64, lang: Lang) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mins = now.saturating_sub(since_ms) / 60_000;
    if mins < 1 {
        i18n::tr(lang, "tray.awayForNow").to_string()
    } else if mins < 60 {
        i18n::tr(lang, "tray.awayForM").replace("{m}", &mins.to_string())
    } else {
        i18n::tr(lang, "tray.awayForHM")
            .replace("{h}", &(mins / 60).to_string())
            .replace("{m}", &(mins % 60).to_string())
    }
}

/// What one Agent's two switches show and what a click on each asks the daemon for.
#[derive(Debug, PartialEq, Eq)]
struct AgentToggles {
    /// "Away mode (this session)" is in effect for the session.
    away_on: bool,
    /// The `SessionSetting` a click on it sends.
    away_click: &'static str,
    /// "Stop using AskHuman (this session)" is on.
    mute_on: bool,
    mute_click: &'static str,
}

/// `own` is the session's own setting (`away` / `mute` / `normal`, `None` = it follows the global
/// switch); while the global switch is on, a session that follows it is away too. Turning "away"
/// off while the global switch is on opts the session out of it ("normal"); otherwise it just drops
/// the session's own setting.
fn agent_toggles(own: Option<&str>, global_on: bool) -> AgentToggles {
    let away_on = match own {
        Some("away") => true,
        Some(_) => false,
        None => global_on,
    };
    let away_click = if away_on {
        if global_on {
            "normal"
        } else {
            "follow"
        }
    } else if own == Some("normal") {
        "follow"
    } else {
        "away"
    };
    let mute_on = own == Some("mute");
    AgentToggles {
        away_on,
        away_click,
        mute_on,
        mute_click: if mute_on { "follow" } else { "mute" },
    }
}

fn checked_label(text: &str, on: bool) -> String {
    if on {
        format!("✓ {text}")
    } else {
        text.to_string()
    }
}

/// Maps the setting named in a tray menu id back to the daemon's enum.
fn parse_session_setting(name: &str) -> Option<crate::daemon::away::SessionSetting> {
    use crate::daemon::away::SessionSetting;
    match name {
        "follow" => Some(SessionSetting::Follow),
        "away" => Some(SessionSetting::Away),
        "mute" => Some(SessionSetting::Mute),
        "normal" => Some(SessionSetting::Normal),
        _ => None,
    }
}

/// Put the everyday destinations first and keep service status next to its controls.
/// 每个节点带稳定 `key`（可点条目的 `key` 即事件路由 id）；由 `TrayMenu::apply` diff 应用——
/// 文字变化只 `set_text`、结构变化才最小增删，绝不整段重建（整段重建会关掉已展开菜单）。
fn build_specs(
    status: TrayStatus,
    lang: Lang,
    data: &TrayData,
    snapshot: &TrayHostSnapshot,
    update_action: &UpdateActionState,
) -> Vec<Node> {
    let up = status == TrayStatus::Running;
    let lifecycle_on = snapshot.lifecycle_any_installed;
    let integration_updates = &snapshot.integration_updates;
    let mut nodes: Vec<Node> = Vec::new();

    // While the wizard's Agent question is open, offer the guide right above Settings.
    if snapshot.setup_pending {
        nodes.push(Node::item(
            "open_setup",
            i18n::tr(lang, "tray.openSetup").to_string(),
            true,
        ));
    }
    nodes.push(Node::item(
        "open_settings",
        i18n::tr(lang, "tray.openSettings").to_string(),
        true,
    ));
    nodes.push(Node::item(
        "open_history",
        i18n::tr(lang, "tray.openHistory").to_string(),
        true,
    ));
    nodes.push(Node::item(
        "open_todos",
        i18n::tr(lang, "tray.openTodos").to_string(),
        true,
    ));
    if lifecycle_on {
        nodes.push(Node::item(
            "open_agents",
            i18n::tr(lang, "tray.openAgents").to_string(),
            true,
        ));
    }

    if up && data.active_requests > 0 {
        nodes.push(Node::separator("sep.pending"));
        let title = i18n::tr(lang, "tray.pendingQuestions")
            .replace("{n}", &data.active_requests.to_string());
        // 有逐条摘要 → 子菜单（点击聚焦对应弹窗）；缺摘要（旧 daemon）→ 退回只读计数行。
        if data.pending_requests.is_empty() {
            nodes.push(Node::item("st.pending_count", title, false));
        } else {
            let children = data
                .pending_requests
                .iter()
                .map(|p| {
                    let base = if p.preview.is_empty() {
                        i18n::tr(lang, "tray.pendingUntitled").to_string()
                    } else {
                        p.preview.clone()
                    };
                    let label = match p.host_name.as_deref().filter(|h| !h.is_empty()) {
                        Some(host) => format!("[{host}] {base}"),
                        None => base,
                    };
                    Node::item(format!("focus_req:{}", p.id), label, true)
                })
                .collect();
            nodes.push(Node::submenu("st.pending_menu", title, true, children));
        }
    }
    // The tray opens the picker. The console checks the chosen computer's capabilities.
    let new_task_available =
        snapshot.local_task_launcher || (up && data.mac_peers.iter().any(|peer| peer.online));
    let agents = if up { data.agents.as_slice() } else { &[] };
    // Reserve a stable row for the first live Agent while the macOS menu tracks the pointer.
    let overview_visible = lifecycle_on && (!agents.is_empty() || cfg!(target_os = "macos"));
    if overview_visible || new_task_available {
        nodes.push(Node::separator("sep.agents_section"));
        if overview_visible {
            let mut children: Vec<Node> = Vec::new();
            for a in agents {
                // Agent 条目前缀用与 /watch 卡片一致的状态圆点，避免仅靠排序区分工作中/空闲。
                // 编号可直接用于 `/msg <编号>`；标题截断 24 字符防菜单过宽。
                let project = if a.project_name.is_empty() {
                    i18n::tr(lang, "autoChannel.noProject").to_string()
                } else {
                    a.project_name.clone()
                };
                let session_title = if a.title.trim().is_empty() {
                    i18n::tr(lang, "autoChannel.noTitle").to_string()
                } else {
                    truncate_chars(a.title.trim(), AGENT_TITLE_MAX_CHARS)
                };
                let fork_prefix = a
                    .forked_from_seq
                    .map(|parent_seq| {
                        format!(
                            "{} · ",
                            i18n::tr(lang, "watch.forkedFrom")
                                .replace("{id}", &format!("#{parent_seq}"))
                        )
                    })
                    .unwrap_or_default();
                let title = format!(
                    "{} · [{}] {}{} — {}（{}）",
                    agent_state_label(&a.state, lang),
                    a.seq,
                    fork_prefix,
                    agent_kind_label(&a.kind),
                    session_title,
                    project
                );
                let mut sub: Vec<Node> = Vec::new();
                // 「在控制台查看」（spec gui-agent-console C10/R4）：打开控制台并定位该会话。
                sub.push(Node::item(
                    format!("goto:{}", a.session_id),
                    i18n::tr(lang, "tray.agentOpenConsole").to_string(),
                    true,
                ));
                if a.forkable {
                    sub.push(Node::item(
                        format!("fork:{}", a.session_id),
                        i18n::tr(lang, "tray.agentFork").to_string(),
                        true,
                    ));
                }
                if tray_allows_ask_now(a) {
                    sub.push(Node::item(
                        format!("ijask:{}", a.session_id),
                        i18n::tr(lang, "tray.agentAskNow").to_string(),
                        true,
                    ));
                }
                if tray_allows_send(a) {
                    let text = if a.pending_interject {
                        i18n::tr(lang, "tray.agentSendMessagePending").to_string()
                    } else {
                        i18n::tr(lang, "tray.agentSendMessage").to_string()
                    };
                    sub.push(Node::item(format!("ij:{}", a.session_id), text, true));
                }
                // 「添加待办」：打开待办窗口并预选该 agent 的项目（需 cwd 才能归属项目）。
                if a.cwd.as_deref().is_some_and(|c| !c.is_empty()) {
                    sub.push(Node::item(
                        format!("todo:{}", a.session_id),
                        i18n::tr(lang, "tray.agentAddTodo").to_string(),
                        true,
                    ));
                }
                if a.focusable {
                    sub.push(Node::item(
                        format!("term:{}", a.session_id),
                        i18n::tr(lang, "tray.agentFocusTerminal").to_string(),
                        true,
                    ));
                }
                // The two per-session switches (special-replies D24). The tray menu has no check
                // items, so an "on" switch carries a leading check mark.
                let toggles = agent_toggles(a.mode.as_deref(), data.away_on());
                sub.push(Node::separator("sep.away"));
                sub.push(Node::item(
                    format!("awayset:{}:{}", toggles.away_click, a.session_id),
                    checked_label(i18n::tr(lang, "tray.agentAway"), toggles.away_on),
                    true,
                ));
                sub.push(Node::item(
                    format!("awayset:{}:{}", toggles.mute_click, a.session_id),
                    checked_label(i18n::tr(lang, "tray.agentMute"), toggles.mute_on),
                    true,
                ));
                if sub.is_empty() {
                    children.push(Node::item(format!("agent:{}", a.session_id), title, false));
                } else {
                    children.push(Node::submenu(
                        format!("agent:{}", a.session_id),
                        title,
                        true,
                        sub,
                    ));
                }
            }
            let (working, idle) = if up {
                (data.agents_working, data.agents_idle)
            } else {
                (0, 0)
            };
            let overview = i18n::tr(lang, "tray.agentOverview")
                .replace("{w}", &working.to_string())
                .replace("{i}", &idle.to_string());
            nodes.push(Node::submenu(
                AGENTS_MENU,
                overview,
                !children.is_empty(),
                children,
            ));
        }
        if new_task_available {
            nodes.push(Node::item(
                "open_new_task",
                i18n::tr(lang, "tray.newTask").to_string(),
                true,
            ));
        }
    }

    if up {
        nodes.push(Node::separator("sep.away"));
        let mut actions = Vec::new();
        let local = data.away.as_ref().and_then(|a| a.global.as_ref());
        let paused = data.paused();
        if let Some(global) = local {
            if paused {
                actions.push(Node::item(
                    "resume_local",
                    i18n::tr(lang, "tray.resume"),
                    true,
                ));
            } else if !data.mac_peers.iter().any(|m| m.online && m.away) {
                actions.push(Node::item("away_end", i18n::tr(lang, "tray.awayEnd"), true));
            } else {
                actions.push(Node::item(
                    "away_end_local",
                    i18n::tr(lang, "tray.awayEndScoped")
                        .replace("{scope}", i18n::tr(lang, "tray.awayThisMac")),
                    true,
                ));
            }
            let status = if paused {
                "tray.pauseStatus"
            } else {
                "tray.awayStatus"
            };
            actions.push(Node::item(
                if paused { "st.paused" } else { "st.away" },
                i18n::tr(lang, status).replace("{d}", &fmt_away_for(global.since_ms, lang)),
                false,
            ));
            actions.push(Node::separator("sep.switch_mode"));
            if paused {
                actions.push(Node::item(
                    "switch_away",
                    i18n::tr(lang, "tray.switchAway"),
                    true,
                ));
            } else {
                actions.push(Node::item(
                    "switch_pause",
                    i18n::tr(lang, "tray.switchPause"),
                    true,
                ));
            }
        } else {
            actions.push(Node::item(
                "st.local",
                i18n::tr(lang, "tray.awayThisMac"),
                false,
            ));
            actions.push(Node::item(
                "away_start",
                i18n::tr(lang, "tray.localAway"),
                true,
            ));
            actions.push(Node::item(
                "pause_local",
                i18n::tr(lang, "tray.pause"),
                true,
            ));
        }
        let mut remote = Vec::new();
        for peer in data.mac_peers.iter().filter(|m| m.away || m.mute_all) {
            let text = if peer.mute_all {
                i18n::tr(lang, "tray.peerPaused").replace("{name}", &peer.name)
            } else {
                away_mac_row(peer, lang)
            };
            remote.push(Node::item(
                format!("st.away.mac:{}", peer.host_id),
                text,
                false,
            ));
        }
        if data.mac_peers.iter().any(|m| m.online && m.away) {
            if let Some(label) = away_end_label(data, lang) {
                remote.push(Node::item("away_end", label, true));
            }
        }
        if !data.mac_peers.is_empty()
            && (local.is_none()
                || data
                    .mac_peers
                    .iter()
                    .any(|m| m.online && !m.away && !m.mute_all))
        {
            let key = if paused || data.mac_peers.iter().any(|m| m.mute_all) {
                "tray.awayAvailable"
            } else {
                "tray.awayAllStart"
            };
            remote.push(Node::item("away_all_start", i18n::tr(lang, key), true));
        }
        if !remote.is_empty() {
            actions.push(Node::separator("sep.away_peers"));
            actions.extend(remote);
        }
        let label = if paused {
            "tray.paused"
        } else if data.any_away() {
            "tray.awayActive"
        } else {
            "tray.awayMode"
        };
        nodes.push(Node::submenu(
            "away_menu",
            i18n::tr(lang, label),
            true,
            actions,
        ));
        if !data.mac_peers.is_empty() {
            let online_count = data.mac_peers.iter().filter(|m| m.online).count();
            let total_count = data.mac_peers.len();
            let mut mac_children: Vec<Node> = data
                .mac_peers
                .iter()
                .map(|m| {
                    let label_key = if !m.online {
                        "tray.macOffline"
                    } else if m.receive_paused {
                        "tray.macPaused"
                    } else {
                        "tray.macOnline"
                    };
                    let label = i18n::tr(lang, label_key).replace("{name}", &m.name);
                    let (pause_key, pause_label) = if m.receive_paused {
                        (
                            format!("mac_pause:off:{}", m.host_id),
                            i18n::tr(lang, "tray.macResumeReceiving"),
                        )
                    } else {
                        (
                            format!("mac_pause:on:{}", m.host_id),
                            i18n::tr(lang, "tray.macPauseReceiving"),
                        )
                    };
                    let (away_key, away_label) = if m.away {
                        (
                            format!("mac_away:end:{}", m.host_id),
                            i18n::tr(lang, "tray.awayEnd"),
                        )
                    } else {
                        (
                            format!("mac_away:start:{}", m.host_id),
                            i18n::tr(lang, "tray.awayStart"),
                        )
                    };
                    Node::submenu(
                        format!("mac_peer:{}", m.host_id),
                        label,
                        true,
                        vec![
                            Node::item(pause_key, pause_label.to_string(), true),
                            Node::item(away_key, away_label.to_string(), m.online && !m.mute_all),
                        ],
                    )
                })
                .collect();
            mac_children.push(Node::separator("sep.mac_peers_bulk"));
            let any_unpaused = data.mac_peers.iter().any(|m| !m.receive_paused);
            let any_paused = data.mac_peers.iter().any(|m| m.receive_paused);
            mac_children.push(Node::item(
                "mac_pause_all",
                i18n::tr(lang, "tray.macPauseAll").to_string(),
                any_unpaused,
            ));
            mac_children.push(Node::item(
                "mac_resume_all",
                i18n::tr(lang, "tray.macResumeAll").to_string(),
                any_paused,
            ));
            nodes.push(Node::submenu(
                "mac_peers_menu",
                i18n::tr(lang, "tray.macsMenu")
                    .replace("{online}", &online_count.to_string())
                    .replace("{total}", &total_count.to_string()),
                true,
                mac_children,
            ));
        }
    }

    nodes.push(Node::separator("sep.update"));
    if let Some(text) = update_action_text(update_action, lang) {
        nodes.push(Node::item("st.update_action", text, false));
    }
    let update_busy = update_action.busy();
    nodes.push(Node::item(
        "check_update",
        i18n::tr(lang, "tray.checkUpdate").to_string(),
        !update_busy,
    ));
    if data.update_available {
        let (id, text) =
            available_update_action(snapshot.update_apply_mode, lang, &data.update_latest);
        nodes.push(Node::item(id, text, !update_busy));
    }
    if up && data.popup_host_adopted && data.popup_host_reloadable {
        nodes.push(Node::item(
            "reload_popup_host",
            i18n::tr(lang, "tray.reloadPopup").to_string(),
            true,
        ));
    }
    // 盘上二进制已换新但窗口开着（自动换新被挡）→ 用户可主动重启宿主完成更新（B2）。
    if snapshot.binary_stale {
        nodes.push(Node::item(
            "host_restart",
            i18n::tr(lang, "tray.restartHost").to_string(),
            true,
        ));
    }
    if !integration_updates.is_empty() {
        nodes.push(Node::item(
            "integration_updates",
            integration_updates_text(integration_updates, lang),
            true,
        ));
    }

    if status == TrayStatus::Unknown {
        return nodes;
    }
    nodes.push(Node::separator("sep.daemon"));
    if snapshot.handoff_failed {
        nodes.push(Node::item(
            "st.handoff_failed",
            match lang {
                Lang::Zh => "自动重启失败，请手动启动后台服务",
                Lang::En => "Automatic restart failed; start the background service manually",
            }
            .to_string(),
            false,
        ));
    }
    let title = if up {
        i18n::tr(lang, "tray.running")
            .replace("{v}", &data.version)
            .replace("{d}", &fmt_uptime(data.uptime_secs))
    } else {
        i18n::tr(lang, "tray.stopped").to_string()
    };
    nodes.push(Node::item("st.title", title, false));
    if data.pending {
        nodes.push(Node::item(
            "st.update_pending",
            pending_update_text(up, data, lang),
            false,
        ));
    }
    if up {
        // A pending update has a more specific drain explanation immediately below the version.
        // Keep this generic row for manual stop/restart drains.
        if data.draining && !data.pending {
            nodes.push(Node::item(
                "st.draining",
                i18n::tr(lang, "tray.draining").to_string(),
                false,
            ));
        }
        if !data.im_connections.is_empty() {
            nodes.push(Node::item(
                "st.im",
                i18n::tr(lang, "tray.imConnections")
                    .replace("{list}", &data.im_connections.join(", ")),
                false,
            ));
        }
        // Channel fault warning (R7): one clickable row per channel; it opens that channel's settings page, which shows the error.
        for issue in &data.channel_issues {
            nodes.push(Node::item(
                format!("chissue:{}", issue.channel),
                i18n::tr(lang, "tray.channelIssue")
                    .replace(
                        "{ch}",
                        &crate::autochannel::channel_label(&issue.channel, lang),
                    )
                    .replace("{t}", &fmt_ago(issue.at_ms, lang)),
                true,
            ));
        }
        nodes.push(Node::item(
            "restart_daemon",
            i18n::tr(lang, "tray.restartDaemon").to_string(),
            true,
        ));
        // 有「工作中」agent 时「停止」无意义：daemon 一停，agent 的生命周期 hook（report_agent_event
        // → ensure_running）或下次 ask 会几秒内把它重新拉起。故隐藏停止项，仅留一行灰色说明。
        if data.agents_working > 0 {
            nodes.push(Node::item(
                "st.stop_blocked",
                i18n::tr(lang, "tray.stopDaemonBlocked").to_string(),
                false,
            ));
        } else {
            nodes.push(Node::item(
                "stop_daemon",
                i18n::tr(lang, "tray.stopDaemon").to_string(),
                true,
            ));
        }
    } else {
        nodes.push(Node::item(
            "start_daemon",
            i18n::tr(lang, "tray.startDaemon").to_string(),
            true,
        ));
    }
    nodes
}

fn available_update_action(
    mode: crate::update::UpdateApplyMode,
    lang: Lang,
    version: &str,
) -> (&'static str, String) {
    let (id, key) = match mode {
        crate::update::UpdateApplyMode::Automatic => ("apply_update", "tray.applyUpdate"),
        crate::update::UpdateApplyMode::ExternallyManaged => ("view_update", "tray.viewUpdate"),
        crate::update::UpdateApplyMode::ManualDirect
        | crate::update::UpdateApplyMode::ManualNpm => {
            ("prepare_update", "tray.prepareManualUpdate")
        }
    };
    (id, i18n::tr(lang, key).replace("{v}", version))
}

fn pending_update_text(up: bool, data: &TrayData, lang: Lang) -> String {
    let version = if data.update_latest.trim().is_empty() {
        i18n::tr(lang, "tray.updateTargetFallback").to_string()
    } else {
        format!("v{}", data.update_latest)
    };
    let key = if !up {
        "tray.updatePendingNextStart"
    } else if data.draining && data.active_requests > 0 {
        "tray.updatePendingWaiting"
    } else if data.draining {
        "tray.updatePendingRestarting"
    } else {
        "tray.updatePendingSwitching"
    };
    i18n::tr(lang, key)
        .replace("{v}", &version)
        .replace("{n}", &data.active_requests.to_string())
}

fn update_action_text(action: &UpdateActionState, lang: Lang) -> Option<String> {
    let text = match action {
        UpdateActionState::Idle => return None,
        UpdateActionState::Checking => i18n::tr(lang, "tray.checkingUpdate").to_string(),
        UpdateActionState::Current => i18n::tr(lang, "tray.updateCurrent").to_string(),
        UpdateActionState::Found(version) => {
            i18n::tr(lang, "tray.updateFound").replace("{v}", version)
        }
        UpdateActionState::CheckFailed(error) => {
            i18n::tr(lang, "tray.checkUpdateFailed").replace("{e}", error)
        }
        UpdateActionState::Applying => i18n::tr(lang, "tray.applyingUpdate").to_string(),
        UpdateActionState::ApplyFailed(error) => {
            i18n::tr(lang, "tray.applyUpdateFailed").replace("{e}", error)
        }
        UpdateActionState::RestartFailed(error) => {
            i18n::tr(lang, "tray.restartHostFailed").replace("{e}", error)
        }
    };
    Some(text)
}

fn compact_update_error(error: &str) -> String {
    let one_line = error.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&one_line, 72)
}

/// agent 家族展示名（托盘 Agent 子菜单标签用；与 `AgentKind::label` 同口径）。
fn agent_kind_label(kind: &str) -> &str {
    match crate::agents::AgentKind::parse(kind) {
        Some(k) => k.label(),
        None => kind,
    }
}

/// 托盘 Agent 条目的状态前缀；复用 /watch 卡片的状态文案与圆点。
fn agent_state_label(state: &str, lang: Lang) -> &'static str {
    match state {
        "working" => i18n::tr(lang, "watch.stateWorking"),
        _ => i18n::tr(lang, "watch.stateIdle"),
    }
}

fn tray_allows_send(agent: &ipc::TrayAgentInfo) -> bool {
    agent.can_send.unwrap_or_else(|| agent.state == "working")
}

fn tray_allows_ask_now(agent: &ipc::TrayAgentInfo) -> bool {
    agent.state == "working" && tray_allows_send(agent)
}

/// Agent 子菜单条目里会话标题的截断长度（与「待答」预览同 24 字符口径）。
const AGENT_TITLE_MAX_CHARS: usize = 24;

/// 按 Unicode 字符截断，超出追加省略号（与 `daemon::request::truncate_chars` 同逻辑）。
fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// 托盘菜单事件分派（由 launch() 的全局 `on_menu_event` 在宿主进程中调用）。
pub fn on_menu_event(app: &AppHandle, id: &str) {
    if id == "open_inbox" {
        tauri::async_runtime::spawn(crate::client::open_inbox());
        return;
    }
    // 待答子菜单项：聚焦对应弹窗（向 daemon 发 FocusRequest，由 daemon 转发到该请求的弹窗进程）。
    if let Some(request_id) = id.strip_prefix("focus_req:") {
        let request_id = request_id.to_string();
        tauri::async_runtime::spawn(async move {
            if let Ok(stream) = crate::client::connect_stream().await {
                let (_r, mut w) = stream.into_split();
                let _ = ipc::write_msg(
                    &mut w,
                    &ClientMsg::FocusRequest {
                        request_id,
                        settings_tab: None,
                    },
                )
                .await;
            }
        });
        return;
    }
    // Agent 子菜单「在控制台查看」：打开（或聚焦）控制台并定位该会话（spec gui-agent-console C10/R4）。
    if let Some(session_id) = id.strip_prefix("goto:") {
        open_window(
            app,
            WindowKind::Agents,
            false,
            None,
            Some(crate::gui_host::InterjectTarget {
                session: session_id.to_string(),
                agent: None,
                cwd: None,
            }),
            None,
            None,
        );
        return;
    }
    if let Some((action, session_id)) = id
        .split_once(':')
        .filter(|(action, _)| matches!(*action, "ij" | "ijask"))
    {
        let (allowed, refusal): (fn(&ipc::TrayAgentInfo) -> bool, _) = if action == "ij" {
            (tray_allows_send, "tray.agentCannotMessage")
        } else {
            (tray_allows_ask_now, "tray.agentNoLongerWorking")
        };
        // The visible menu may still show an action from before the latest daemon snapshot.
        let info = app.try_state::<HostState>().and_then(|s| {
            if !s.daemon_up.load(Ordering::SeqCst) {
                return None;
            }
            s.data
                .lock()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.session_id == session_id && allowed(a))
                .cloned()
        });
        let Some(a) = info else {
            use tauri_plugin_dialog::DialogExt;
            let lang = app.state::<HostState>().lang();
            app.dialog()
                .message(i18n::tr(lang, refusal))
                .title("AskHuman")
                .show(|_| {});
            return;
        };
        if action == "ij" {
            open_window(
                app,
                WindowKind::Interject,
                false,
                None,
                Some(crate::gui_host::InterjectTarget {
                    session: a.session_id,
                    agent: Some(a.kind),
                    cwd: a.cwd,
                }),
                None,
                None,
            );
        } else {
            // Ask Me Now appends to the queue without opening a composer.
            tauri::async_runtime::spawn(async move {
                match crate::client::interject_append(
                    a.session_id,
                    QUICK_ASK_INTERJECT.to_string(),
                    vec![],
                    None,
                )
                .await
                {
                    Ok(receipt) if receipt["status"] == "accepted" => {}
                    Ok(receipt) => {
                        eprintln!("askhuman: cannot send Ask Me Now: {}", receipt["message"])
                    }
                    Err(error) => eprintln!("askhuman: cannot send Ask Me Now: {error}"),
                }
            });
        }
        return;
    }
    // Agent 子菜单的两个开关（离开模式 / 不再使用 AskHuman，此会话）：id 里带着要设成的值。
    if let Some(rest) = id.strip_prefix("awayset:") {
        if let Some((setting, session_id)) = rest.split_once(':') {
            if let Some(setting) = parse_session_setting(setting) {
                let op = crate::daemon::away::AwayOp::Session {
                    session_key: crate::daemon::away::sid_key(session_id),
                    setting,
                    note: None,
                };
                tauri::async_runtime::spawn(async move {
                    let _ = crate::client::away_op(op).await;
                });
            }
        }
        return;
    }
    // Channel problem rows (R7): open the settings page of that channel, which shows the error.
    if let Some(channel) = id.strip_prefix("chissue:") {
        open_window_settings_tab(app, &format!("remote/{channel}"));
        return;
    }
    if id == "integration_updates" {
        open_window_settings_tab(app, "agents");
        return;
    }
    // Agent 子菜单「添加待办」：打开（或聚焦）待办窗口并预选该 agent 的项目（cwd → git 根）。
    // 前端收到预选项目即自动聚焦新增输入框。项目解析失败时仍开窗（由前端自选默认）。
    if let Some(session_id) = id.strip_prefix("todo:") {
        let cwd = app.try_state::<HostState>().and_then(|s| {
            s.data
                .lock()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.session_id == session_id)
                .and_then(|a| a.cwd.clone())
        });
        let project = cwd
            .map(|c| crate::project::detect_from(std::path::Path::new(&c)))
            .filter(|k| !k.is_empty());
        open_window(app, WindowKind::Todos, false, project, None, None, None);
        return;
    }
    if let Some(session_id) = id.strip_prefix("fork:") {
        open_window(
            app,
            WindowKind::ForkTask,
            false,
            None,
            Some(crate::gui_host::InterjectTarget {
                session: session_id.to_string(),
                agent: None,
                cwd: None,
            }),
            None,
            None,
        );
        return;
    }
    // Agent 子菜单「聚焦终端」：AppleScript 可能阻塞（授权弹窗等），放后台线程。
    if let Some(session_id) = id.strip_prefix("term:") {
        let focus = app.try_state::<HostState>().and_then(|s| {
            s.data
                .lock()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.session_id == session_id)
                .map(|a| (a.pid, a.launch_id.clone()))
        });
        if let Some((pid, launch_id)) = focus {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = crate::commands::focus_agent_terminal(pid, launch_id).await {
                    if err
                        .contains(crate::integrations::terminal_focus::REX_REMOTE_CONTROL_REQUIRED)
                    {
                        use tauri_plugin_dialog::DialogExt;
                        let lang = handle.state::<HostState>().lang();
                        handle
                            .dialog()
                            .message(i18n::tr(lang, "tray.rexRemoteControlRequired"))
                            .title("AskHuman")
                            .show(|_| {});
                    }
                }
            });
        }
        return;
    }
    if let Some(rest) = id.strip_prefix("mac_pause:") {
        if let Some((mode, host_id)) = rest.split_once(':') {
            let paused = match mode {
                "on" => true,
                "off" => false,
                _ => return,
            };
            let known = app.try_state::<HostState>().is_some_and(|s| {
                s.data
                    .lock()
                    .unwrap()
                    .mac_peers
                    .iter()
                    .any(|m| m.host_id == host_id)
            });
            if known {
                let host_id = host_id.to_string();
                tauri::async_runtime::spawn(async move {
                    let _ =
                        crate::client::ios_op(ipc::IosOp::MacSetReceivePaused { host_id, paused })
                            .await;
                });
            }
        }
        return;
    }
    if let Some(rest) = id.strip_prefix("mac_away:") {
        if let Some((mode, host_id)) = rest.split_once(':') {
            let op = match mode {
                "start" => crate::daemon::away::AwayOp::Start { note: None },
                "end" => crate::daemon::away::AwayOp::End,
                _ => return,
            };
            let online = app.try_state::<HostState>().is_some_and(|s| {
                s.data
                    .lock()
                    .unwrap()
                    .mac_peers
                    .iter()
                    .any(|m| m.host_id == host_id && m.online)
            });
            if online {
                let host_id = host_id.to_string();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::client::target_away_op(ipc::AwayScope::Host(host_id), op).await;
                });
            }
        }
        return;
    }
    if id == "mac_pause_all" || id == "mac_resume_all" {
        let paused = id == "mac_pause_all";
        let host_ids: Vec<String> = app
            .try_state::<HostState>()
            .map(|s| {
                s.data
                    .lock()
                    .unwrap()
                    .mac_peers
                    .iter()
                    .filter(|m| m.receive_paused != paused)
                    .map(|m| m.host_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if !host_ids.is_empty() {
            tauri::async_runtime::spawn(async move {
                for host_id in host_ids {
                    let _ =
                        crate::client::ios_op(ipc::IosOp::MacSetReceivePaused { host_id, paused })
                            .await;
                }
            });
        }
        return;
    }
    match id {
        "open_settings" => open_window(app, WindowKind::Settings, false, None, None, None, None),
        // The tray entry only exists while the Agent question is open, so it starts on that page.
        "open_setup" => open_window(
            app,
            WindowKind::Setup,
            false,
            Some("agents".to_string()),
            None,
            None,
            None,
        ),
        // Neutral tray entry: focus without resetting when already open, or start on all projects.
        "open_history" => {
            open_window_as(app, WindowKind::History, true, None, None, None, None, true)
        }
        "open_agents" => open_window(app, WindowKind::Agents, false, None, None, None, None),
        // Neutral tray entry: focus without switching when already open, or start on All todos.
        "open_todos" => open_window_as(app, WindowKind::Todos, false, None, None, None, None, true),
        // 托盘「新建 Agent 任务」（spec gui-agent-task-launch）：无预选打开通用表单。
        "open_new_task" => open_window(app, WindowKind::NewTask, false, None, None, None, None),
        "check_update" => {
            let Some(state) = app.try_state::<HostState>() else {
                return;
            };
            {
                let mut action = state.update_action.lock().unwrap();
                if action.busy() {
                    return;
                }
                *action = UpdateActionState::Checking;
            }
            refresh_on_main(app);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match crate::update::check_fresh().await {
                    Ok(info) => {
                        let info = crate::update::persist_check_result(info, true);
                        sync_checked_update(&app, &info, true);
                        crate::client::notify_update_state_changed().await;
                    }
                    Err(error) => {
                        sync_update_check_error(&app, &error.to_string());
                    }
                }
            });
        }
        "apply_update" => {
            let Some(state) = app.try_state::<HostState>() else {
                return;
            };
            {
                let mut action = state.update_action.lock().unwrap();
                if action.busy() {
                    return;
                }
                *action = UpdateActionState::Applying;
            }
            refresh_on_main(app);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let result = match crate::update::ensure_automatic_apply_allowed() {
                    Ok(()) => crate::update::select_updater().apply(None).await,
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => {
                        crate::update::state::set_pending(true);
                        if let Some(state) = app.try_state::<HostState>() {
                            let mut data = state.data.lock().unwrap();
                            data.update_available = false;
                            data.pending = true;
                            *state.update_action.lock().unwrap() = UpdateActionState::Idle;
                        }
                        refresh_on_main(&app);
                        // Persisted state tells every open surface that the update is pending; the
                        // Hello fingerprint check immediately starts graceful daemon replacement.
                        crate::client::notify_update_applied().await;
                        app.state::<HostState>().probe(TrayProbe::Binary);
                    }
                    Err(error) => {
                        if let Some(state) = app.try_state::<HostState>() {
                            *state.update_action.lock().unwrap() = UpdateActionState::ApplyFailed(
                                compact_update_error(&error.to_string()),
                            );
                        }
                        refresh_on_main(&app);
                    }
                }
            });
        }
        // Settings owns the second confirmation and preserves the exact Direct/npm next step
        // before starting the helper that will close this GUI Host.
        "prepare_update" | "view_update" => open_window(
            app,
            WindowKind::Settings,
            false,
            Some("general#manual-update".to_string()),
            None,
            None,
            None,
        ),
        "reload_popup_host" => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let err = match crate::client::reload_popup_host(false).await {
                    Ok(outcome) if outcome.status == "reloaded" || outcome.status == "noHost" => {
                        None
                    }
                    Ok(outcome) => Some(outcome.message.unwrap_or(outcome.status)),
                    Err(e) => Some(e),
                };
                if let Some(error) = err {
                    use tauri_plugin_dialog::DialogExt;
                    let lang = handle.state::<HostState>().lang();
                    handle
                        .dialog()
                        .message(i18n::tr(lang, "tray.reloadPopupFailed").replace("{e}", &error))
                        .title("AskHuman")
                        .show(|_| {});
                }
            });
        }
        // B2：用户主动重启宿主完成二进制换新（窗口开着也重启——用户已知情选择）。
        "host_restart" => {
            app.state::<HostState>().probe(TrayProbe::Restart);
        }
        "away_start" | "away_end_local" | "pause_local" | "resume_local" | "switch_pause"
        | "switch_away" => {
            use crate::daemon::away::{AwayOp, GlobalMode};
            use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
            let op = match id {
                "away_start" => AwayOp::Start { note: None },
                "away_end_local" => AwayOp::End,
                _ => AwayOp::SetGlobal {
                    mode: match id {
                        "resume_local" => GlobalMode::Off,
                        "switch_away" => GlobalMode::Away,
                        _ => GlobalMode::Mute,
                    },
                    note: None,
                },
            };
            let handle = app.clone();
            let apply = move |confirmed| {
                if confirmed {
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = crate::client::away_op(op).await {
                            handle
                                .dialog()
                                .message(error)
                                .title("AskHuman")
                                .show(|_| {});
                        }
                    });
                }
            };
            if matches!(id, "switch_away" | "switch_pause") {
                let lang = app.state::<HostState>().lang();
                let key = if id == "switch_away" {
                    "tray.confirmAway"
                } else {
                    "tray.confirmPause"
                };
                app.dialog()
                    .message(i18n::tr(lang, key))
                    .title("AskHuman")
                    .buttons(MessageDialogButtons::OkCancel)
                    .show(apply);
            } else {
                apply(true);
            }
        }
        // The way out ends away mode on this Mac and on every other Mac that has it on; one that
        // cannot be reached keeps its status row and is named in the dialog.
        "away_end" | "away_all_start" => {
            let (scope, op) = if id == "away_end" {
                (ipc::AwayScope::AllAway, crate::daemon::away::AwayOp::End)
            } else {
                (
                    ipc::AwayScope::AllOnline,
                    crate::daemon::away::AwayOp::Start { note: None },
                )
            };
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(results) = crate::client::target_away_op(scope, op).await {
                    let (lang, peers) = {
                        let state = handle.state::<HostState>();
                        let peers = state.data.lock().unwrap().mac_peers.clone();
                        (state.lang(), peers)
                    };
                    let issues = away_issues(&results, &peers, lang);
                    if !issues.is_empty() {
                        use tauri_plugin_dialog::DialogExt;
                        handle
                            .dialog()
                            .message(
                                i18n::tr(lang, "tray.awayPartial")
                                    .replace("{list}", &issues.join(", ")),
                            )
                            .title("AskHuman")
                            .show(|_| {});
                    }
                }
            });
        }
        "start_daemon" => {
            tauri::async_runtime::spawn(async {
                let _ = crate::client::ensure_running().await;
            });
        }
        "restart_daemon" => {
            let handle = app.clone();
            hold_while(async move {
                use crate::client::DaemonRestartOutcome;
                use tauri_plugin_dialog::DialogExt;
                let (key, reason) = match crate::client::restart_daemon_graceful().await {
                    DaemonRestartOutcome::Restarted => return,
                    DaemonRestartOutcome::Deferred { reason, .. } => {
                        ("tray.restartDaemonDeferred", reason)
                    }
                    DaemonRestartOutcome::Blocked { reason, .. } => {
                        ("tray.restartDaemonFailed", reason)
                    }
                };
                let lang = handle.state::<HostState>().lang();
                handle
                    .dialog()
                    .message(i18n::tr(lang, key).replace("{e}", &reason))
                    .title("AskHuman")
                    .show(|_| {});
            });
        }
        "stop_daemon" => {
            tauri::async_runtime::spawn(async {
                let _ = crate::client::request_stop(false).await;
            });
        }
        _ => {}
    }
}

// ===== 窗口管理 =====

/// Pure predicate: whether a hosted auxiliary window opened or focused right now should be pinned
/// at the floating popup window level.
fn should_pin_above_popup_for(
    always_on_top: bool,
    daemon_up: bool,
    active_requests: usize,
) -> bool {
    always_on_top && daemon_up && active_requests > 0
}

/// Whether a hosted auxiliary window opened or focused right now should float alongside an active
/// always-on-top popup (which lives in a separate `--popup-host` process).
pub(crate) fn should_pin_above_popup(app: &AppHandle, cfg: &AppConfig) -> bool {
    app.try_state::<HostState>()
        .map(|s| {
            let daemon_up = s.daemon_up.load(Ordering::SeqCst);
            let data = s.data.lock().unwrap();
            if daemon_up && data.inbox_pinned {
                true
            } else if cfg.general.new_window_design {
                false
            } else {
                should_pin_above_popup_for(
                    cfg.general.always_on_top,
                    daemon_up,
                    data.active_requests,
                )
            }
        })
        .unwrap_or(false)
}

/// Pure predicate: whether a config reload should promote currently focused hosted windows.
/// Only an actual `false -> true` toggle of `general.alwaysOnTop` while a popup is active
/// promotes focused windows; unrelated config saves must leave window levels untouched.
fn should_promote_focused_on_config_change(
    prev_always_on_top: bool,
    new_always_on_top: bool,
    daemon_up: bool,
    active_requests: usize,
) -> bool {
    !prev_always_on_top && should_pin_above_popup_for(new_always_on_top, daemon_up, active_requests)
}

fn mark_initial_status_done(app: &AppHandle) {
    if let Some(state) = app.try_state::<HostState>() {
        if !state.first_status_done.swap(true, Ordering::Release) {
            state.first_status_notify.notify_waiters();
        }
    }
}

/// On cold start (e.g. `menuBarIcon = off`), wait briefly for the initial daemon status probe so
/// the very first `OpenWindow` sees the live `active_requests` instead of racing ahead of it.
async fn wait_for_initial_status(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    if state.first_status_done.load(Ordering::Acquire) {
        return;
    }
    let notified = state.first_status_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if state.first_status_done.load(Ordering::Acquire) {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_millis(250), notified).await;
}

/// Track whether a hosted auxiliary window is currently pinned above a floating popup.
pub(crate) fn record_window_pin(app: &AppHandle, label: &str, pinned: bool) {
    if !is_hosted_label(label) {
        return;
    }
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    state.pinned_windows.lock().unwrap().set(label, pinned);
}

/// Restore any previously pinned hosted auxiliary windows back to the normal window level when no
/// floating popup can be on screen (or `general.alwaysOnTop` is off). Must run on the main thread.
fn unpin_hosted_windows_if_not_needed(app: &AppHandle, cfg: &AppConfig) {
    let should_pin = should_pin_above_popup(app, cfg);
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    let labels = state
        .pinned_windows
        .lock()
        .unwrap()
        .drain_if_unpinned(should_pin);
    for label in labels {
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.set_always_on_top(false);
        }
    }
}

/// Schedule a main-thread unpin pass only when at least one hosted auxiliary window is tracked as
/// pinned, avoiding main-thread hops during idle tray state updates.
fn schedule_unpin_hosted_windows(app: &AppHandle) {
    let has_pinned = app
        .try_state::<HostState>()
        .map(|s| !s.pinned_windows.lock().unwrap().is_empty())
        .unwrap_or(false);
    if !has_pinned {
        return;
    }
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        let cfg = app2.state::<HostState>().config();
        unpin_hosted_windows_if_not_needed(&app2, &cfg);
    });
}

/// Finalize opening or focusing a hosted auxiliary window on the main thread.
///
/// Newly created windows in an accessory app need one explicit `set_focus()` to activate and order
/// above a floating popup; reused windows were already raised and focused inside `create_*_window`.
/// Recording the pin before re-checking `should_pin_above_popup` closes the race where the last
/// active request ends between computing `pin_above_popup` and registering the window.
pub(crate) fn finish_hosted_window_open(
    app: &AppHandle,
    cfg: &AppConfig,
    label: &str,
    created: bool,
    pin_above_popup: bool,
) {
    record_window_pin(app, label, pin_above_popup);
    if created {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.set_focus();
        }
    }
    if pin_above_popup {
        unpin_hosted_windows_if_not_needed(app, cfg);
    }
    recount_windows(app);
}

/// 在宿主进程内打开（或聚焦）指定窗口，并刷新窗口计数 / 续命。须在主线程调用。
/// `param` 按窗口类型复用：历史窗口 = 调用方项目 key（默认过滤到该项目，None 用宿主自身项目）；
/// 设置窗口 = 初始定位 tab（如 "channel"，None 用默认 tab）；待办/新建任务窗口 = 预选项目 key；
/// 安装向导窗口 = 目标页（`agents` | `remote` | `done`，None 用第一页）。
/// `target.session` 用于 Agent 窗口预选或插话窗口唯一键；`target.agent/cwd` 仅插话窗口使用；
/// `todo` preselects a todo in Todos or NewTask.
pub(crate) fn open_window(
    app: &AppHandle,
    kind: WindowKind,
    all: bool,
    param: Option<String>,
    target: Option<crate::gui_host::InterjectTarget>,
    todo: Option<String>,
    history_target: Option<crate::gui_host::HistoryOpenTarget>,
) {
    open_window_as(app, kind, all, param, target, todo, history_target, false);
}

/// [`open_window`] that can also perform a neutral open (`keep`), focusing an already-open
/// History or Todos window without changing its current scope.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_window_as(
    app: &AppHandle,
    kind: WindowKind,
    all: bool,
    param: Option<String>,
    target: Option<crate::gui_host::InterjectTarget>,
    todo: Option<String>,
    history_target: Option<crate::gui_host::HistoryOpenTarget>,
    keep: bool,
) {
    if matches!(kind, WindowKind::Todos) {
        // Perf harness only (`ASKHUMAN_PERF_ID` in the host's env); no-op otherwise.
        crate::perf::mark_env("todos.host.open");
    }
    let cfg = app.state::<HostState>().config();
    if matches!(kind, WindowKind::Settings) && app.get_webview_window("settings").is_none() {
        let ensure_daemon = cfg.general.new_window_design;
        // Also check a running daemon when newWindowDesign is off, so an already-open embedded
        // Settings panel is reused instead of spawning a second standalone Settings window.
        let try_inbox = ensure_daemon || app.state::<HostState>().daemon_up.load(Ordering::SeqCst);
        if try_inbox {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let routed = if ensure_daemon {
                    crate::client::open_inbox_settings(param.as_deref()).await
                } else {
                    crate::client::open_inbox_settings_if_running(param.as_deref()).await
                };
                if routed.is_err() {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        let pin = should_pin_above_popup(&handle, &cfg);
                        match crate::app::create_settings_window(
                            &handle,
                            &cfg,
                            pin,
                            param.as_deref(),
                        ) {
                            Ok(created) => {
                                finish_hosted_window_open(&handle, &cfg, "settings", created, pin)
                            }
                            Err(_) => recount_windows(&handle),
                        }
                    });
                }
            });
            return;
        }
    }
    // The popup lives in a separate helper process; infer floating-popup presence from daemon
    // state so an auxiliary window opened/focused from it can order above the popup.
    let pin_above_popup = should_pin_above_popup(app, &cfg);
    let r = match kind {
        WindowKind::Settings => {
            crate::app::create_settings_window(app, &cfg, pin_above_popup, param.as_deref())
        }
        WindowKind::History => crate::app::create_history_window(
            app,
            &cfg,
            all,
            param.as_deref(),
            history_target.as_ref(),
            keep,
            pin_above_popup,
        ),
        WindowKind::Agents => crate::app::create_agents_window(
            app,
            &cfg,
            crate::app::AgentsOpenTarget::Session(target.as_ref().map(|t| t.session.as_str())),
            None,
            pin_above_popup,
        ),
        WindowKind::Interject => match &target {
            Some(t) => crate::app::create_interject_window(app, &cfg, t, None, pin_above_popup),
            None => return, // session 缺失：无法定位目标 agent，忽略。
        },
        // `param` 槽位在待办窗口语义下是「预选项目 key」（spec todo-whats-next D9）。
        WindowKind::Todos => crate::app::create_todos_window(
            app,
            &cfg,
            param.as_deref(),
            todo.as_deref(),
            pin_above_popup,
        ),
        // Route NewTask openings directly into the Agents window's embedded New Task pane.
        WindowKind::NewTask => crate::app::create_agents_window(
            app,
            &cfg,
            crate::app::AgentsOpenTarget::NewTask {
                project: param.as_deref(),
                todo: todo.as_deref(),
            },
            None,
            pin_above_popup,
        ),
        WindowKind::ForkTask => match &target {
            Some(t) => crate::app::create_fork_task_window(app, &cfg, &t.session, pin_above_popup),
            None => return,
        },
        // `param` = the wizard page to show (docs/specs/onboarding.md).
        WindowKind::Setup => {
            crate::app::create_setup_window(app, &cfg, param.as_deref(), pin_above_popup)
        }
    };
    if let Ok(created) = r {
        let label = match kind {
            WindowKind::Settings => "settings".to_string(),
            WindowKind::History => "history".to_string(),
            WindowKind::Agents | WindowKind::NewTask => "agents".to_string(),
            WindowKind::Todos => "todos".to_string(),
            WindowKind::ForkTask => "fork-task".to_string(),
            WindowKind::Setup => "setup".to_string(),
            WindowKind::Interject => target
                .as_ref()
                .map(|t| crate::app::interject_window_label(&t.session, None))
                .unwrap_or_default(),
        };
        finish_hosted_window_open(app, &cfg, &label, created, pin_above_popup);
        // Agent 订阅**不在此处启动**：必须等前端注册好 `agents-updated` 监听后再经命令触发
        // （`start_agents_subscription` → `restart_agents_subscription`），否则 daemon 的首帧
        // 立即快照会早于监听而丢失，导致窗口长时间停在 Loading。
    } else {
        recount_windows(app);
    }
}

/// Open (or focus) the settings window at `place`, a page or sub-page such as `remote/telegram`
/// (used by the tray's channel problem rows). An open window is moved through the
/// `settings-goto-tab` event in `create_settings_window`; a new one takes the place in its URL.
fn open_window_settings_tab(app: &AppHandle, tab: &str) {
    open_window(
        app,
        WindowKind::Settings,
        false,
        Some(tab.to_string()),
        None,
        None,
        None,
    );
}

/// 重算宿主承载的窗口数，并据此维护续命连接与退出判定。可在任意线程调用（只读窗口表 + 原子）。
pub fn recount_windows(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    let open_labels: std::collections::HashSet<String> = app
        .webview_windows()
        .keys()
        .filter(|l| is_hosted_label(l))
        .cloned()
        .collect();
    let n = open_labels.len();
    state
        .pinned_windows
        .lock()
        .unwrap()
        .retain_open(&open_labels);
    state.windows_open.store(n, Ordering::SeqCst);
    if n > 0 {
        state.ever_open.store(true, Ordering::SeqCst);
    }
    // Agent 窗口已关 → 停订阅（释放 daemon 连接，避免长命宿主借订阅一直把 daemon 续命）。
    if app.get_webview_window("agents").is_none() {
        stop_agents_subscription(app);
    }
    update_keepalive(app);
    // B1：最后一个窗口关闭时立即检查二进制换新（不等 15s 轮询），避免长命宿主拿旧版
    // 继续服务。off 模式除外——下方 evaluate_exit 本来就会退出，re-exec 徒增一次空跑。
    if n == 0 && state.mode() != MenuBarIconMode::Off {
        state.probe(TrayProbe::Binary);
    }
    evaluate_exit(app);
}

/// （重）启动 agent 状态订阅：停掉旧的，再开一条新订阅。由前端在监听就绪后经命令触发——重启可让
/// daemon 重推一帧立即快照，从而每次开窗都能立刻拿到数据（长命宿主复用旧订阅则会首屏长 Loading）。
pub fn restart_agents_subscription(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    let mut slot = state.agents_sub.lock().unwrap();
    if let Some(old) = slot.take() {
        old.notify_one(); // 停旧订阅任务
    }
    let stop = Arc::new(Notify::new());
    *slot = Some(stop.clone());
    crate::app::spawn_agents_subscription(app.clone(), Some(stop));
}

/// 停掉 agent 状态订阅（agent 窗口关闭时调用）。
pub fn stop_agents_subscription(app: &AppHandle) {
    crate::app::reset_agents_goto_state();
    if let Some(state) = app.try_state::<HostState>() {
        if let Some(old) = state.agents_sub.lock().unwrap().take() {
            old.notify_one();
        }
    }
}

/// 维护「窗口期续命连接」（spec D5）：有窗口且 daemon 在跑 → 持一条普通连接（计入 daemon active）；
/// 无窗口或 daemon 不在 → 关闭。
fn update_keepalive(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    let windows = state.windows_open.load(Ordering::SeqCst);
    let up = state.daemon_up.load(Ordering::SeqCst);
    let mut ka = state.keepalive.lock().unwrap();
    if windows > 0 && up && ka.is_none() {
        let stop = Arc::new(Notify::new());
        *ka = Some(stop.clone());
        tauri::async_runtime::spawn(keepalive_task(stop));
    } else if (windows == 0 || !up) && ka.is_some() {
        if let Some(stop) = ka.take() {
            stop.notify_one();
        }
    }
}

/// 续命连接任务：开一条普通连接给 daemon（不发消息，纯占位计入 active），直到被通知停止或 daemon 断开。
async fn keepalive_task(stop: Arc<Notify>) {
    // 仅给「正在运行的」daemon 续命：用普通 connect（不 ensure_running），连不上即不续命。
    if let Ok(stream) = crate::client::connect_stream().await {
        let (r, _w) = stream.into_split();
        let mut reader = BufReader::new(r);
        tokio::select! {
            _ = stop.notified() => {}
            _ = async {
                // daemon 主动断开（如换新退出）→ 读到 EOF 即结束。
                while let Ok(Some(_)) = ipc::read_msg::<_, ServerMsg>(&mut reader).await {}
            } => {}
        }
        // stream 在此 drop → 连接关闭 → daemon active -= 1（重新计时空闲退出）。
    }
}

/// The Host's own app handle, for work that has to reach it from a plain command.
static HOST_APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// Runs `work` in the background and keeps this Host process alive until it ends, even when every
/// window is closed: a job started from a window (such as the short watch after a Cursor launch)
/// must not be cut off by the Host exiting with its last window. Outside a Host the work simply
/// runs.
pub fn hold_while<F>(work: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let app = HOST_APP.get().cloned();
    if let Some(state) = app.as_ref().and_then(|app| app.try_state::<HostState>()) {
        state.holds.fetch_add(1, Ordering::SeqCst);
    }
    tauri::async_runtime::spawn(async move {
        work.await;
        if let Some(app) = app {
            if let Some(state) = app.try_state::<HostState>() {
                state.holds.fetch_sub(1, Ordering::SeqCst);
            }
            evaluate_exit(&app);
        }
    });
}

/// The menu-bar mode whose idle policy this Host actually follows (spec D16).
///
/// `always` means the Host outlives its daemon: it stays resident and shows the stopped state.
/// That is only sound where something owns the residency. The formal instance has a login item
/// that restarts the Host, and its icon is the user's own to see and quit. A Dev, isolated or
/// fixture instance (`is_dev_instance_context`) has neither, so a resident Host there is an
/// orphan nobody can restart or stop: `daemon stop` leaves it behind, every install re-execs it,
/// and each throw-away home leaves one more icon in the menu bar. Those instances therefore run
/// `always` as `active`: the Host lives only while its daemon or one of its windows does.
fn effective_mode(configured: MenuBarIconMode) -> MenuBarIconMode {
    effective_mode_for(configured, crate::dev_instance::is_dev_instance_context())
}

fn effective_mode_for(configured: MenuBarIconMode, instance_context: bool) -> MenuBarIconMode {
    match configured {
        MenuBarIconMode::Always if instance_context => MenuBarIconMode::Active,
        other => other,
    }
}

/// Whether a Host with no window and no background job exits (spec D4/D5/§5.4). `settled` means
/// it has shown a window or outlived its start-up grace, so an early evaluation cannot end a Host
/// before its first `OpenWindow` request arrives.
fn exits_when_idle(mode: MenuBarIconMode, settled: bool, daemon_up: bool) -> bool {
    match mode {
        // off: the Host exists only for its windows, so it exits once they are all closed.
        MenuBarIconMode::Off => settled,
        // active: daemon gone and no window -> the icon disappears and the Host exits.
        MenuBarIconMode::Active => settled && !daemon_up,
        // always: resident; the icon shows the stopped state instead of the Host exiting.
        MenuBarIconMode::Always => false,
    }
}

/// Whether nothing keeps this Host alive and its idle policy says to exit: no window, no held
/// background job, and `exits_when_idle` for the mode it effectively runs in.
fn idle_exit_due(state: &HostState) -> bool {
    state.windows_open.load(Ordering::SeqCst) == 0
        && state.holds.load(Ordering::SeqCst) == 0
        && exits_when_idle(
            effective_mode(state.mode()),
            state.ever_open.load(Ordering::SeqCst) || state.grace_over.load(Ordering::SeqCst),
            state.daemon_up.load(Ordering::SeqCst),
        )
}

/// 宿主退出判定（spec D4/D5/D16/§5.4）。可在任意线程调用。
fn evaluate_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    if idle_exit_due(&state) {
        app.exit(0);
    }
}

// ===== 自有 IPC 监听（gui-host.sock）=====

fn start_ipc_listener(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let listener = match crate::gui_host::bind() {
            Ok(l) => l,
            Err(error) => {
                eprintln!("[gui-host] bind IPC listener: {error}");
                return;
            }
        };
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let app = app.clone();
                    tauri::async_runtime::spawn(handle_host_conn(stream, app));
                }
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn ah_tray_status_register(status_item: *const std::ffi::c_void);
    fn ah_tray_status_rect(out_rect: *mut f64) -> bool;
}

#[cfg(target_os = "macos")]
async fn query_tray_rect(app: &AppHandle) -> Option<crate::gui_host::TrayIconRect> {
    use crate::gui_host::TrayIconRect;

    let (tx, rx) = tokio::sync::oneshot::channel();
    if app
        .run_on_main_thread(move || {
            let mut values = [0.0; 8];
            // SAFETY: executed on the main thread with an eight-double output buffer.
            let rect = unsafe { ah_tray_status_rect(values.as_mut_ptr()) }.then(|| {
                let [x, y, width, height, screen_x, screen_y, screen_width, screen_height] = values;
                TrayIconRect {
                    x,
                    y,
                    width,
                    height,
                    screen_x,
                    screen_y,
                    screen_width,
                    screen_height,
                }
            });
            let _ = tx.send(rect);
        })
        .is_err()
    {
        return None;
    }
    rx.await.ok().flatten()
}

async fn handle_host_conn(stream: transport::Stream, app: AppHandle) {
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);
    while let Ok(Some(msg)) = ipc::read_msg::<_, HostMsg>(&mut reader).await {
        match msg {
            HostMsg::OpenWindowV7(target) => {
                if let Err(reason) = target.validate() {
                    let _ = ipc::write_msg(&mut w, &HostMsg::OpenWindowRejectedV7 { reason }).await;
                    return;
                }
                wait_for_initial_status(&app).await;
                let app2 = app.clone();
                let (tx, rx) = tokio::sync::oneshot::channel();
                if app
                    .run_on_main_thread(move || {
                        let cfg = app2.state::<HostState>().config();
                        let pin_above_popup = should_pin_above_popup(&app2, &cfg);
                        let host = Some(target.target_host.as_str());
                        let (result, label) = match target.kind {
                            WindowKind::Agents => (
                                crate::app::create_agents_window(
                                    &app2,
                                    &cfg,
                                    crate::app::AgentsOpenTarget::Session(
                                        target.session.as_deref(),
                                    ),
                                    host,
                                    pin_above_popup,
                                ),
                                "agents".to_string(),
                            ),
                            WindowKind::NewTask => (
                                crate::app::create_agents_window(
                                    &app2,
                                    &cfg,
                                    crate::app::AgentsOpenTarget::NewTask {
                                        project: target.project.as_deref(),
                                        todo: target.todo.as_deref(),
                                    },
                                    host,
                                    pin_above_popup,
                                ),
                                "agents".to_string(),
                            ),
                            WindowKind::Interject => {
                                let Some(session) = target.session else {
                                    return;
                                };
                                let label = crate::app::interject_window_label(&session, host);
                                (
                                    crate::app::create_interject_window(
                                        &app2,
                                        &cfg,
                                        &crate::gui_host::InterjectTarget {
                                            session,
                                            agent: None,
                                            cwd: None,
                                        },
                                        host,
                                        pin_above_popup,
                                    ),
                                    label,
                                )
                            }
                            _ => return,
                        };
                        let ok = match result {
                            Ok(created) => {
                                finish_hosted_window_open(
                                    &app2,
                                    &cfg,
                                    &label,
                                    created,
                                    pin_above_popup,
                                );
                                true
                            }
                            Err(_) => false,
                        };
                        let _ = tx.send(ok);
                    })
                    .is_ok()
                    && rx.await == Ok(true)
                {
                    let _ = ipc::write_msg(
                        &mut w,
                        &HostMsg::OpenWindowAcceptedV7 {
                            protocol_version: ipc::PROTOCOL_VERSION,
                        },
                    )
                    .await;
                } else {
                    let _ = ipc::write_msg(
                        &mut w,
                        &HostMsg::OpenWindowRejectedV7 {
                            reason: crate::gui_host::TargetWindowError::OpenFailed,
                        },
                    )
                    .await;
                }
                return;
            }
            HostMsg::OpenWindowRejectedV7 { .. } | HostMsg::OpenWindowAcceptedV7 { .. } => return,
            HostMsg::OpenWindow {
                kind,
                all,
                project,
                session,
                agent,
                cwd,
                todo,
                history_target,
                keep,
            } => {
                // 回执（让客户端确认已受理），再到主线程开窗。
                let _ = ipc::write_msg(&mut w, &HostMsg::Ping).await;
                wait_for_initial_status(&app).await;
                let target = session.map(|session| crate::gui_host::InterjectTarget {
                    session,
                    agent,
                    cwd,
                });
                let app2 = app.clone();
                let _ = app.run_on_main_thread(move || {
                    open_window_as(
                        &app2,
                        kind,
                        all,
                        project,
                        target,
                        todo,
                        history_target,
                        keep,
                    )
                });
            }
            HostMsg::Ping => {
                let probe = serde_json::json!({"type":"ping", "systemFixture":crate::development::routing::fixture().ok().flatten()});
                let _ = ipc::write_msg(&mut w, &probe).await;
            }
            HostMsg::QueryTrayRect => {
                #[cfg(target_os = "macos")]
                let rect = query_tray_rect(&app).await;
                #[cfg(not(target_os = "macos"))]
                let rect = None;
                let _ = ipc::write_msg(&mut w, &HostMsg::TrayRect { rect }).await;
            }
            HostMsg::TrayRect { .. } => return,
            HostMsg::ReloadConfig => {
                let _ = ipc::write_msg(&mut w, &HostMsg::Ping).await;
                let app2 = app.clone();
                let _ = tokio::task::spawn_blocking(move || reload_config_now(&app2)).await;
            }
            HostMsg::CloseSettings => {
                let _ = ipc::write_msg(&mut w, &HostMsg::Ping).await;
                let app2 = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(window) = app2.get_webview_window("settings") {
                        let _ = window.close();
                    }
                });
            }
            HostMsg::OpenTestPopup => {
                let _ = ipc::write_msg(&mut w, &HostMsg::Ping).await;
                crate::commands::spawn_test_popup();
            }
            HostMsg::Shutdown => {
                // Confirm that the shutdown frame was consumed before the client starts checking
                // for pipe disappearance. This removes a named-pipe close race on Windows.
                let _ = ipc::write_msg(&mut w, &HostMsg::Ping).await;
                // `AppHandle::exit` can wait for a Settings update-check task (HTTP timeout 30s),
                // keeping the Windows executable locked. This is a cooperative Host-only shutdown
                // after daemon drain: release Tauri resources, then terminate this process.
                app.cleanup_before_exit();
                std::process::exit(0);
            }
        }
    }
}

// ===== daemon 状态订阅（非保活）=====

fn start_status_subscription(app: AppHandle) {
    // 事件驱动重连信号：daemon metadata 出现/变化（daemon 起停）即唤醒下方循环立即重连，
    // 取代「daemon 关着时每 2s 盲连」的忙轮询。配 30s 兜底超时防漏事件。
    let state_event = Arc::new(Notify::new());
    spawn_daemon_state_watch(state_event.clone(), app.clone());
    tauri::async_runtime::spawn(async move {
        let initial = initial_tray_data();
        *app.state::<HostState>().data.lock().unwrap() = initial;
        loop {
            // Subscribe even in `MenuBarIconMode::Off` while the Host is alive: `TraySubscribe` is
            // non-keepalive, and hosted windows still need live `active_requests` to coordinate
            // window level with floating popups (and keepalive while open).
            if let Ok(stream) = crate::client::connect_stream().await {
                let (r, mut w) = stream.into_split();
                let mut reader = BufReader::new(r);
                if ipc::write_msg(&mut w, &ClientMsg::TraySubscribe)
                    .await
                    .is_ok()
                {
                    set_daemon_up(&app, true);
                    loop {
                        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                            Ok(Some(ServerMsg::TrayState {
                                // Always true in a frame from a live daemon; the host takes
                                // liveness from the connection itself (`set_daemon_up`).
                                running: _,
                                version,
                                uptime_secs,
                                active_requests,
                                im_connections,
                                draining,
                                agents_working,
                                agents_idle,
                                update_available,
                                update_latest,
                                pending,
                                pending_requests,
                                agents,
                                channel_issues,
                                away,
                                mac_peers,
                                popup_host_adopted,
                                popup_host_reloadable,
                                inbox_pinned,
                            })) => {
                                let persisted = crate::update::state::load();
                                let (update_available, update_latest, pending) =
                                    merge_update_status(
                                        update_available,
                                        update_latest,
                                        pending,
                                        &persisted,
                                        &crate::update::current_version(),
                                    );
                                if let Some(state) = app.try_state::<HostState>() {
                                    let mut data = state.data.lock().unwrap();
                                    let unpinned = data.inbox_pinned && !inbox_pinned;
                                    *data = TrayData {
                                        version,
                                        uptime_secs,
                                        active_requests,
                                        im_connections,
                                        draining,
                                        agents_working,
                                        agents_idle,
                                        update_available,
                                        update_latest,
                                        pending,
                                        pending_requests,
                                        agents,
                                        channel_issues,
                                        away,
                                        mac_peers,
                                        popup_host_adopted,
                                        popup_host_reloadable,
                                        inbox_pinned,
                                    };
                                    drop(data);
                                    if unpinned || (active_requests == 0 && !inbox_pinned) {
                                        schedule_unpin_hosted_windows(&app);
                                    }
                                }
                                mark_initial_status_done(&app);
                                refresh_on_main(&app);
                                if pending {
                                    app.state::<HostState>().probe(TrayProbe::Binary);
                                }
                            }
                            Ok(Some(_)) => {} // 忽略未知 / 其它变体（兼容）。
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
            // 断连：daemon 空闲退出 / 停止 / 换新。刷新会因签名不变而仅在「运行→停止」首刷生效。
            set_daemon_up(&app, false);
            mark_initial_status_done(&app);
            refresh_on_main(&app);
            evaluate_exit(&app);
            // 事件驱动重连：等 daemon metadata 出现/变化即重连，30s 兜底防漏事件。
            tokio::select! {
                _ = state_event.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
        }
    });
}

fn daemon_state_signal_path() -> std::path::PathBuf {
    crate::daemon::lifecycle::meta_path()
}

/// Watch the cross-platform daemon metadata file. Unlike the transport endpoint, this is a real
/// filesystem path on both Unix and Windows, and its create/remove lifecycle mirrors daemon start
/// and stop closely enough to wake the status subscription immediately.
fn spawn_daemon_state_watch(event: Arc<Notify>, app: AppHandle) {
    std::thread::spawn(move || {
        use notify::{RecursiveMode, Watcher};
        use std::sync::mpsc::channel;
        let state_path = daemon_state_signal_path();
        let Some(name) = state_path.file_name().map(|n| n.to_os_string()) else {
            return;
        };
        let Some(dir) = state_path.parent().map(|d| d.to_path_buf()) else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let (tx, rx) = channel::<()>();
        let mut watcher =
            match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(ev) = res {
                    // Reading daemon.json (inotify `Access` events) says nothing about the daemon.
                    if crate::daemon::config_watch::is_file_change(&ev, &name)
                        || crate::daemon::config_watch::is_file_change(
                            &ev,
                            std::ffi::OsStr::new("daemon-handoff.json"),
                        )
                    {
                        let _ = tx.send(());
                    }
                }
            }) {
                Ok(w) => w,
                Err(_) => return,
            };
        if watcher.watch(&dir, RecursiveMode::NonRecursive).is_err() {
            return;
        }
        // 收到事件即唤醒订阅循环（Notify 会暂存一个许可，避免错过唤醒）。
        while rx.recv().is_ok() {
            app.state::<HostState>().probe(TrayProbe::Binary);
            event.notify_one();
        }
    });
}

fn set_daemon_up(app: &AppHandle, up: bool) {
    let mut became_up = false;
    if let Some(state) = app.try_state::<HostState>() {
        let was_up = state.daemon_up.swap(up, Ordering::SeqCst);
        became_up = up && !was_up && state.first_status_done.load(Ordering::Acquire);
        if !up {
            // Clear stale active_requests on disconnect so a subsequent reconnect cannot observe
            // the previous connection's count before the first TrayState frame arrives.
            let mut data = state.data.lock().unwrap();
            data.active_requests = 0;
            data.inbox_pinned = false;
        }
    }
    if became_up {
        app.state::<HostState>().probe(TrayProbe::Reconnected);
    }
    if !up {
        schedule_unpin_hosted_windows(app);
    }
    update_keepalive(app);
}

fn refresh_on_main(app: &AppHandle) {
    let app2 = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        // The capsule follows live daemon data independently of menu readiness and signature.
        crate::app::away_capsule::sync(&app2);
        refresh_tray(&app2);
    }) {
        eprintln!("[gui-host] dispatch tray refresh: {error}");
    }
}

// ===== Configuration and login items =====

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginChange {
    Startup,
    Mode(MenuBarIconMode),
}

struct LoginJob {
    change: LoginChange,
    done: tokio::sync::oneshot::Sender<()>,
}

fn start_login_worker(
    jobs: mpsc::Receiver<LoginJob>,
    apply: impl Fn(LoginChange) + Send + 'static,
) {
    std::thread::spawn(move || {
        for job in jobs {
            apply(job.change);
            if job.done.send(()).is_err() {
                eprintln!("[gui-host] login item completion receiver dropped");
            }
        }
    });
}

fn queue_login_item(state: &HostState, change: LoginChange) {
    let (done, completion) = tokio::sync::oneshot::channel();
    // Take the hold before publishing Off. Enqueue synchronously on main so the executor
    // cannot reorder a slow startup install and a later uninstall.
    hold_while(async move {
        if completion.await.is_err() {
            eprintln!("[gui-host] login item worker stopped before completing {change:?}");
        }
    });
    if state.login_items.send(LoginJob { change, done }).is_err() {
        eprintln!("[gui-host] could not queue login item change {change:?}");
    }
}

fn apply_login_item(app: &AppHandle, change: LoginChange) {
    use crate::integrations::login_item;
    let result = match change {
        // Onboarding D13: a new installation requires an explicit choice.
        LoginChange::Startup if !crate::onboarding::state::login_item_gate_open() => return,
        LoginChange::Startup | LoginChange::Mode(MenuBarIconMode::Always) => {
            login_item::ensure_installed()
        }
        LoginChange::Mode(MenuBarIconMode::Off | MenuBarIconMode::Active) => {
            login_item::uninstall()
        }
    };
    if let Err(error) = result {
        eprintln!("[gui-host] login item {change:?}: {error}");
    }
    if matches!(change, LoginChange::Mode(_)) {
        crate::onboarding::state::mark_background_decided();
        emit_setup_status_changed(app);
    }
}

fn start_config_watch(app: AppHandle) {
    std::thread::spawn(move || {
        if let Err(error) = watch_host_config(&app) {
            eprintln!("[gui-host] config watcher stopped: {error}");
        }
    });
}

fn watch_host_config(app: &AppHandle) -> anyhow::Result<()> {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc::RecvTimeoutError;

    let dir = crate::paths::config_dir();
    std::fs::create_dir_all(&dir)?;
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        match res {
            Ok(event) if crate::daemon::config_watch::is_config_change(&event) => {
                // The receiver closes on host shutdown.
                let _ = tx.send(());
            }
            Ok(_) => {}
            Err(error) => eprintln!("[gui-host] config watcher: {error}"),
        }
    })?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;

    // Read once after registration to catch writes between CLI startup and watcher setup.
    // Any writes during that read are already queued for the normal debounced pass.
    reload_host_config(app, true)?;
    while rx.recv().is_ok() {
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
        reload_host_config(app, false)?;
    }
    Ok(())
}

/// Immediately reload `config.json` on GUI Host when disk changed, bypassing FSEvents latency.
pub(crate) fn reload_config_now(app: &AppHandle) {
    if app.try_state::<HostState>().is_none() {
        return;
    }
    let _ = reload_host_config(app, true);
}

fn reload_host_config(app: &AppHandle, skip_if_unchanged: bool) -> anyhow::Result<()> {
    let cfg = match AppConfig::try_load_without_secrets() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("[gui-host] reload config: {error}");
            return Ok(());
        }
    };
    if skip_if_unchanged {
        // Avoid redundant tray/menu refreshes and settings broadcasts when disk matches memory.
        let initial = app.state::<HostState>().config();
        if serde_json::to_value(initial.as_ref())? == serde_json::to_value(&cfg)? {
            return Ok(());
        }
    }
    let solid_bg = (cfg.general.window_effect == WindowEffect::Solid)
        .then(|| super::background_for(super::resolved_theme(&cfg)));
    let host = app.clone();
    app.run_on_main_thread(move || apply_config(&host, cfg, solid_bg))?;
    Ok(())
}

/// 应用新配置（主线程）：语言热切换、模式切换（建/移图标 + 登录项 + 活动策略）。
fn apply_config(app: &AppHandle, cfg: AppConfig, solid_bg: Option<tauri::window::Color>) {
    let Some(state) = app.try_state::<HostState>() else {
        return;
    };
    let old = state.config();
    if !old.channels.popup.remember_size && cfg.channels.popup.remember_size {
        super::popup_size::discard_pending_geometry();
    }
    let old_mode = old.general.menu_bar_icon;
    let new_mode = cfg.general.menu_bar_icon;
    if new_mode != old_mode {
        queue_login_item(&state, LoginChange::Mode(new_mode));
    }
    let cfg = Arc::new(cfg);
    *state.config.lock().unwrap() = cfg.clone();
    let cfg = cfg.as_ref();
    let theme = super::window_theme(cfg);
    for window in app.webview_windows().into_values() {
        if let Err(error) = window.set_theme(theme) {
            eprintln!("[gui-host] set theme for {}: {error}", window.label());
        }
    }
    if let Some(bg) = solid_bg {
        super::refresh_solid_window_backgrounds(app, bg);
    }
    {
        use tauri::Emitter;
        if let Err(error) = app.emit("settings-updated", &cfg.general.clone().for_display()) {
            eprintln!("[gui-host] emit settings update: {error}");
        }
        if let Err(error) = app.emit(
            "agent-collaboration-updated",
            &cfg.agent_collaboration.clone().for_display(),
        ) {
            eprintln!("[gui-host] emit agent collaboration update: {error}");
        }
    }
    let persistent = cfg.general.new_window_design;
    let prev_persistent = old.general.new_window_design;
    let always_on_top = cfg.general.always_on_top && !persistent;
    let prev_always_on_top = old.general.always_on_top && !prev_persistent;
    let daemon_up = state.daemon_up.load(Ordering::SeqCst);
    let active_requests = state.data.lock().unwrap().active_requests;
    if should_promote_focused_on_config_change(
        prev_always_on_top,
        always_on_top,
        daemon_up,
        active_requests,
    ) {
        // Always on Top was just toggled `false -> true` while a popup is active: promote any
        // currently focused hosted window (e.g., Settings where the user toggled it) so the popup
        // does not jump over it, without auto-raising unfocused background windows.
        let mut promoted = false;
        for (label, w) in app.webview_windows() {
            if is_hosted_label(&label) && w.is_focused().unwrap_or(false) {
                let _ = w.set_always_on_top(true);
                record_window_pin(app, &label, true);
                promoted = true;
            }
        }
        if promoted {
            unpin_hosted_windows_if_not_needed(app, cfg);
        }
    } else if !always_on_top {
        unpin_hosted_windows_if_not_needed(app, cfg);
    }
    let new_lang = Lang::resolve(&cfg.general.language);
    // The application menu's wording and its "Open AskHuman" entry follow these two settings.
    super::app_menu::refresh(app, new_lang, persistent);
    *state.lang.lock().unwrap() = new_lang;

    if new_mode != old_mode || prev_persistent != persistent {
        apply_activation_policy(app, new_mode, persistent);
    }
    if new_mode == MenuBarIconMode::Off && new_mode != old_mode {
        let menu = state.tray_menu.lock().unwrap().take();
        *state.menu_sig.lock().unwrap() = None;
        #[cfg(target_os = "macos")]
        // SAFETY: config changes run on the main thread when tearing down the tray icon.
        unsafe {
            ah_tray_status_register(std::ptr::null());
        }
        drop(app.remove_tray_by_id(TRAY_ID));
        drop(menu);
        crate::app::away_capsule::sync(app);
        evaluate_exit(app);
    }

    // 守护进程生命周期换挡：切到「保活」即视为一次触发——立即拉起 daemon（若未运行）。
    // 登录项（开机自启）由 daemon 自身在启动 / on_config_changed 时同步（见 daemon::sync_daemon_login_item），
    // 宿主这里只负责「立即起」，避免开了开关却看不到效果。关掉保活不强杀：让 daemon 按原空闲策略自然退出。
    let new_life = cfg.general.daemon_lifecycle;
    let old_life = old.general.daemon_lifecycle;
    if new_life != old_life && new_life == DaemonLifecycleMode::KeepAlive {
        tauri::async_runtime::spawn(async {
            let _ = crate::client::ensure_running().await;
        });
    }

    state.probe(TrayProbe::Full);
}

// ===== 二进制换新（spec D11）=====

fn start_binary_watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            app.state::<HostState>().probe(TrayProbe::Binary);
        }
    });
}

impl TrayHostSnapshot {
    fn refresh_platform(&mut self, state: &HostState) {
        self.handoff_failed = crate::daemon::handoff::failed();
        self.dark_tray = is_dark_tray();
        self.binary_stale = host_disk_fingerprint(state).differs_from(
            state
                .startup_fp
                .get()
                .expect("tray worker captured startup fingerprint"),
        );
    }
}

/// The worker is the only snapshot writer. Release its mutex before probing or dispatching.
fn update_binary_stale(app: &AppHandle, state: &HostState) {
    let Some(mut snapshot) = state.snapshot.lock().unwrap().clone() else {
        return;
    };
    snapshot.refresh_platform(state);
    let mut current = state.snapshot.lock().unwrap();
    if current.as_ref() == Some(&snapshot) {
        return;
    }
    *current = Some(snapshot);
    drop(current);
    refresh_on_main(app);
}

fn can_restart(state: &HostState, manual: bool) -> bool {
    state
        .snapshot
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.binary_stale)
        && state.holds.load(Ordering::SeqCst) == 0
        && (manual
            || (state.mode() != MenuBarIconMode::Off
                && state.windows_open.load(Ordering::SeqCst) == 0
                && !idle_exit_due(state)))
}

fn maybe_refresh_binary(app: &AppHandle, state: &HostState, manual: bool) {
    if !can_restart(state, manual) || !crate::development::routing::replacement_compatible() {
        return;
    }
    #[cfg(target_os = "macos")]
    let has_login_item = crate::integrations::login_item::instance_has_login_item();
    #[cfg(not(target_os = "macos"))]
    let has_login_item = false;
    let host = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        // A window could have opened or the host could have become idle during the disk check.
        let state = host.state::<HostState>();
        if can_restart(&state, manual) {
            restart_host(&host, &state, has_login_item);
        }
    }) {
        eprintln!("[gui-host] dispatch binary replacement: {error}");
    }
}

fn host_disk_fingerprint(state: &HostState) -> Fingerprint {
    if state.executable_path.as_os_str().is_empty() {
        lifecycle::launch_fingerprint()
    } else {
        lifecycle::fingerprint_at(&state.executable_path)
    }
}

/// Whether a host replacing itself may just exit and let launchd's `KeepAlive` start the new
/// binary. That holds only when the login item (the KeepAlive plist) really exists: with
/// `menuBarIcon = always` but no login item (a fresh install before the user chose, or a Dev
/// instance) nothing would restart the host, so it must spawn its successor itself.
fn restart_via_launchd(mode: MenuBarIconMode, has_login_item: bool) -> bool {
    mode == MenuBarIconMode::Always && has_login_item
}

/// 用盘上（新）二进制重启宿主：释放单实例锁；always 且登录项在则交 launchd KeepAlive 重启，
/// 其它自我 re-exec。
fn restart_host(app: &AppHandle, state: &HostState, has_login_item: bool) {
    let executable_path = state.executable_path.clone();
    release_lock();
    if restart_via_launchd(state.mode(), has_login_item) {
        app.exit(0);
        return;
    }
    let spawned = if executable_path.as_os_str().is_empty() {
        crate::gui_host::spawn_detached()
    } else {
        crate::gui_host::spawn_detached_from(&executable_path)
    };
    match spawned {
        Ok(()) => app.exit(0),
        Err(error) => {
            // Keep serving from the in-memory old image if the new disk image could not launch.
            // Reacquiring the lock prevents another Host from racing this recovery path.
            if acquire_singleton() {
                *state.update_action.lock().unwrap() =
                    UpdateActionState::RestartFailed(compact_update_error(&error.to_string()));
                refresh_on_main(app);
            } else {
                app.exit(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host() -> HostState {
        let mut config = AppConfig::default();
        config.general.menu_bar_icon = MenuBarIconMode::Active;
        HostState::new(&config, mpsc::channel().0, mpsc::channel().0)
    }

    #[test]
    fn local_setup_is_available_while_a_connected_daemon_has_not_sent_a_frame() {
        let state = test_host();
        state.daemon_up.store(true, Ordering::SeqCst);
        assert_eq!(state.tray_status(), TrayStatus::Unknown);
        let snapshot = TrayHostSnapshot {
            setup_pending: true,
            ..Default::default()
        };
        let data = TrayData::default();
        let action = UpdateActionState::Idle;
        let local = build_specs(state.tray_status(), Lang::En, &data, &snapshot, &action);
        assert!(has_item(&local, "open_setup"));
        assert!(has_item(&local, "open_settings"));
        for key in ["st.title", "start_daemon", "restart_daemon", "stop_daemon"] {
            assert!(!has_item(&local, key));
        }
        let sig = |status| menu_signature(status, Lang::En, &data, &snapshot, &action);
        state.first_status_done.store(true, Ordering::Release);
        assert_eq!(state.tray_status(), TrayStatus::Running);
        assert_ne!(sig(TrayStatus::Unknown), sig(state.tray_status()));
        state.daemon_up.store(false, Ordering::SeqCst);
        assert_eq!(state.tray_status(), TrayStatus::Stopped);
        assert_ne!(sig(TrayStatus::Unknown), sig(state.tray_status()));
    }

    #[test]
    fn explicit_setup_notification_survives_an_earlier_probe_observing_the_mutation() {
        use TrayProbe::*;
        for requests in [[Full, IntegrationChanged], [IntegrationChanged, Full]] {
            let batch = TrayProbeBatch::collect(requests.into_iter());
            assert!(batch.needs_full_probe());
            assert!(batch.notify_setup(false));
        }
        let remote = TrayProbeBatch::collect([Full, Binary].into_iter());
        assert!(!remote.notify_setup(true));
        let reconnect = TrayProbeBatch::collect([Reconnected].into_iter());
        assert!(!reconnect.notify_setup(false));
        assert!(reconnect.notify_setup(true));
    }

    #[test]
    fn queued_restart_rechecks_windows_holds_and_idle_exit() {
        let state = test_host();
        state.daemon_up.store(true, Ordering::SeqCst);
        state.ever_open.store(true, Ordering::SeqCst);
        assert!(!can_restart(&state, false));
        *state.snapshot.lock().unwrap() = Some(TrayHostSnapshot {
            binary_stale: true,
            ..Default::default()
        });
        assert!(can_restart(&state, false));
        state.windows_open.store(1, Ordering::SeqCst);
        assert!(!can_restart(&state, false));
        assert!(can_restart(&state, true));
        state.windows_open.store(0, Ordering::SeqCst);
        state.holds.store(1, Ordering::SeqCst);
        assert!(!can_restart(&state, false));
        assert!(!can_restart(&state, true));
        state.holds.store(0, Ordering::SeqCst);
        state.daemon_up.store(false, Ordering::SeqCst);
        assert!(!can_restart(&state, false));
    }

    #[test]
    fn a_slow_login_install_finishes_before_the_queued_uninstall() {
        let (sender, jobs) = mpsc::channel();
        let (started, installing) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let (applied, order) = mpsc::channel();
        start_login_worker(jobs, move |change| {
            if change == LoginChange::Startup {
                started.send(()).unwrap();
                resume.recv().unwrap();
            }
            applied.send(change).unwrap();
        });
        let enqueue = |change| {
            let (done, completion) = tokio::sync::oneshot::channel();
            sender.send(LoginJob { change, done }).unwrap();
            completion
        };
        let install = enqueue(LoginChange::Startup);
        installing.recv().unwrap();
        let off = LoginChange::Mode(MenuBarIconMode::Off);
        let uninstall = enqueue(off);
        assert_eq!(order.try_recv(), Err(mpsc::TryRecvError::Empty));
        release.send(()).unwrap();
        install.blocking_recv().unwrap();
        uninstall.blocking_recv().unwrap();
        assert_eq!(order.recv().unwrap(), LoginChange::Startup);
        assert_eq!(order.recv().unwrap(), off);
    }

    #[test]
    fn snapshot_drives_the_signature_and_the_menu_without_platform_probes() {
        let data = TrayData {
            update_available: true,
            update_latest: "1.2.0".into(),
            ..Default::default()
        };
        let sig = |snapshot: &TrayHostSnapshot| {
            menu_signature(
                TrayStatus::Stopped,
                Lang::En,
                &data,
                snapshot,
                &UpdateActionState::Idle,
            )
        };
        let mut snapshot = TrayHostSnapshot::default();
        let mut previous = sig(&snapshot);
        let changes: [fn(&mut TrayHostSnapshot); 5] = [
            |s| s.local_task_launcher = true,
            |s| s.handoff_failed = true,
            |s| s.update_apply_mode = crate::update::UpdateApplyMode::Automatic,
            |s| s.lifecycle_any_installed = true,
            |s| s.binary_stale = true,
        ];
        for change in changes {
            change(&mut snapshot);
            let next = sig(&snapshot);
            assert_ne!(previous, next);
            previous = next;
        }
        let menu = build_specs(
            TrayStatus::Stopped,
            Lang::En,
            &data,
            &snapshot,
            &UpdateActionState::Idle,
        );
        for key in [
            "open_new_task",
            "st.handoff_failed",
            "apply_update",
            "open_agents",
            "host_restart",
        ] {
            assert!(has_item(&menu, key), "{key}");
        }
    }

    #[test]
    fn daemon_status_watch_uses_real_metadata_file() {
        let path = daemon_state_signal_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("daemon.json")
        );
        assert!(!path.to_string_lossy().starts_with(r"\\.\pipe\"));
    }

    #[test]
    fn host_restart_delegates_to_launchd_only_when_the_login_item_exists() {
        for mode in [
            MenuBarIconMode::Off,
            MenuBarIconMode::Active,
            MenuBarIconMode::Always,
        ] {
            for has_login_item in [false, true] {
                let expected = mode == MenuBarIconMode::Always && has_login_item;
                assert_eq!(
                    restart_via_launchd(mode, has_login_item),
                    expected,
                    "mode {mode:?}, login item {has_login_item}"
                );
            }
        }
    }

    #[test]
    fn only_the_formal_instance_keeps_an_always_host_resident() {
        for configured in [
            MenuBarIconMode::Off,
            MenuBarIconMode::Active,
            MenuBarIconMode::Always,
        ] {
            // The formal instance follows its configured mode as written.
            assert_eq!(effective_mode_for(configured, false), configured);
            // A Dev / isolated / fixture instance has nothing to own a resident Host, so only
            // `always` changes meaning: it runs as `active`.
            let expected = if configured == MenuBarIconMode::Always {
                MenuBarIconMode::Active
            } else {
                configured
            };
            assert_eq!(
                effective_mode_for(configured, true),
                expected,
                "configured {configured:?} in an instance context"
            );
        }
    }

    #[test]
    fn idle_host_exit_policy_follows_the_mode() {
        use MenuBarIconMode::{Active, Always, Off};
        // (mode, settled, daemon_up, exits)
        let cases = [
            (Off, false, false, false),
            (Off, false, true, false),
            (Off, true, false, true),
            (Off, true, true, true),
            (Active, false, false, false),
            (Active, false, true, false),
            (Active, true, false, true),
            (Active, true, true, false),
            (Always, false, false, false),
            (Always, false, true, false),
            (Always, true, false, false),
            (Always, true, true, false),
        ];
        for (mode, settled, daemon_up, exits) in cases {
            assert_eq!(
                exits_when_idle(mode, settled, daemon_up),
                exits,
                "mode {mode:?}, settled {settled}, daemon up {daemon_up}"
            );
        }
    }

    #[test]
    fn an_instance_host_leaves_with_its_daemon_but_the_formal_one_stays() {
        // The leak this guards: a throw-away test home defaults to `always`, its daemon is
        // stopped, and the Host used to stay forever, re-exec'd by every install.
        let instance = effective_mode_for(MenuBarIconMode::Always, true);
        assert!(exits_when_idle(instance, true, false));
        // While the instance's daemon is up, its Host (and icon) is still served.
        assert!(!exits_when_idle(instance, true, true));
        // Before the start-up grace is over, an early evaluation must not end it.
        assert!(!exits_when_idle(instance, false, false));

        // The formal instance keeps its resident Host with the daemon gone.
        let formal = effective_mode_for(MenuBarIconMode::Always, false);
        assert!(!exits_when_idle(formal, true, false));
    }

    fn item<'a>(nodes: &'a [Node], key: &str) -> (&'a str, bool) {
        nodes
            .iter()
            .find_map(|node| match node {
                Node::Item {
                    key: node_key,
                    text,
                    enabled,
                } if node_key == key => Some((text.as_str(), *enabled)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing menu item {key}"))
    }

    fn has_item(nodes: &[Node], key: &str) -> bool {
        nodes.iter().any(|node| match node {
            Node::Item { key: node_key, .. } => node_key == key,
            _ => false,
        })
    }

    #[test]
    fn tray_agent_title_marks_fork_parent_sequence() {
        let nodes = build_specs(
            TrayStatus::Running,
            Lang::Zh,
            &TrayData {
                agents_working: 1,
                agents: vec![ipc::TrayAgentInfo {
                    session_id: "child".to_string(),
                    seq: 6,
                    kind: "codex".to_string(),
                    title: "同一个标题".to_string(),
                    forked_from_seq: Some(5),
                    project_name: "HumanInLoop".to_string(),
                    cwd: Some("/tmp/HumanInLoop".to_string()),
                    state: "working".to_string(),
                    can_send: None,
                    pending_interject: false,
                    focusable: true,
                    forkable: true,
                    pid: Some(42),
                    launch_id: None,
                    mode: None,
                }],
                ..Default::default()
            },
            &TrayHostSnapshot {
                lifecycle_any_installed: true,
                ..Default::default()
            },
            &UpdateActionState::Idle,
        );
        let agent_title = nodes
            .iter()
            .find_map(|node| match node {
                Node::Submenu { key, children, .. } if key == "agents_menu" => {
                    children.iter().find_map(|child| match child {
                        Node::Submenu { key, text, .. } if key == "agent:child" => Some(text),
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("forked agent submenu");
        assert!(agent_title.contains("[6] 从 #5 分叉 · Codex"));
    }

    #[test]
    fn cached_update_is_available_without_daemon() {
        let state = crate::update::state::UpdateState {
            latest_version: "1.2.0".to_string(),
            ..Default::default()
        };
        assert!(cached_update_available(&state, "1.1.9"));
        assert!(!cached_update_available(&state, "1.2.0"));

        let dismissed = crate::update::state::UpdateState {
            dismissed_versions: vec!["1.2.0".to_string()],
            ..state
        };
        assert!(!cached_update_available(&dismissed, "1.1.9"));
    }

    #[test]
    fn manual_check_survives_stale_daemon_snapshots() {
        let persisted = crate::update::state::UpdateState {
            latest_version: "1.2.0".to_string(),
            ..Default::default()
        };
        assert_eq!(
            merge_update_status(false, String::new(), false, &persisted, "1.1.0"),
            (true, "1.2.0".to_string(), false)
        );

        let pending = crate::update::state::UpdateState {
            pending: true,
            ..persisted.clone()
        };
        assert_eq!(
            merge_update_status(true, "1.2.0".to_string(), false, &pending, "1.1.0"),
            (false, "1.2.0".to_string(), true)
        );

        let dismissed = crate::update::state::UpdateState {
            dismissed_versions: vec!["1.2.0".to_string()],
            ..persisted
        };
        assert_eq!(
            merge_update_status(true, "1.1.5".to_string(), false, &dismissed, "1.1.0"),
            (false, "1.2.0".to_string(), false)
        );
    }

    #[test]
    fn checked_result_updates_tray_data_without_daemon_frame() {
        let mut data = TrayData::default();
        apply_checked_update(
            &mut data,
            &crate::update::UpdateInfo {
                available: true,
                current_version: "1.1.0".to_string(),
                latest_version: "1.2.0".to_string(),
                release_notes: String::new(),
                source_url: String::new(),
                is_npm: false,
                apply_mode: crate::update::UpdateApplyMode::Automatic,
                manual_command: String::new(),
            },
        );
        assert!(data.update_available);
        assert_eq!(data.update_latest, "1.2.0");
    }

    #[test]
    fn current_result_is_visible_and_check_remains_available() {
        let nodes = build_specs(
            TrayStatus::Stopped,
            Lang::En,
            &TrayData::default(),
            &TrayHostSnapshot::default(),
            &UpdateActionState::Current,
        );
        assert_eq!(
            item(&nodes, "st.update_action"),
            ("AskHuman is up to date", false)
        );
        assert_eq!(item(&nodes, "check_update"), ("Check for Updates", true));
    }

    #[test]
    fn found_result_remains_visible_after_menu_closes() {
        let nodes = build_specs(
            TrayStatus::Stopped,
            Lang::En,
            &TrayData {
                update_available: true,
                update_latest: "1.2.0".to_string(),
                ..Default::default()
            },
            &TrayHostSnapshot::default(),
            &UpdateActionState::Found("1.2.0".to_string()),
        );
        assert_eq!(
            item(&nodes, "st.update_action"),
            ("Update found: v1.2.0", false)
        );
        assert_eq!(item(&nodes, "check_update"), ("Check for Updates", true));
        let (action_id, _) =
            available_update_action(crate::update::UpdateApplyMode::default(), Lang::En, "1.2.0");
        assert!(item(&nodes, action_id).1);
    }

    #[test]
    fn applying_disables_concurrent_update_actions() {
        let data = TrayData {
            update_available: true,
            update_latest: "1.2.0".to_string(),
            ..Default::default()
        };
        let nodes = build_specs(
            TrayStatus::Stopped,
            Lang::En,
            &data,
            &TrayHostSnapshot::default(),
            &UpdateActionState::Applying,
        );
        assert_eq!(
            item(&nodes, "st.update_action"),
            ("Updating AskHuman…", false)
        );
        assert!(!item(&nodes, "check_update").1);
        let (action_id, _) =
            available_update_action(crate::update::UpdateApplyMode::default(), Lang::En, "1.2.0");
        assert!(!item(&nodes, action_id).1);
    }

    #[test]
    fn unsigned_windows_update_action_routes_to_manual_preparation() {
        assert_eq!(
            available_update_action(
                crate::update::UpdateApplyMode::ManualDirect,
                Lang::En,
                "1.2.0"
            ),
            (
                "prepare_update",
                "Prepare manual update to v1.2.0…".to_string()
            )
        );
        assert_eq!(
            available_update_action(
                crate::update::UpdateApplyMode::ExternallyManaged,
                Lang::En,
                "1.2.0"
            ),
            ("view_update", "View update v1.2.0…".to_string())
        );
        assert_eq!(
            available_update_action(crate::update::UpdateApplyMode::Automatic, Lang::En, "1.2.0").0,
            "apply_update"
        );
    }

    #[test]
    fn pending_update_explains_why_the_running_version_is_still_old() {
        let nodes = build_specs(
            TrayStatus::Running,
            Lang::En,
            &TrayData {
                version: "1.1.0".to_string(),
                active_requests: 2,
                draining: true,
                update_latest: "1.2.0".to_string(),
                pending: true,
                ..Default::default()
            },
            &TrayHostSnapshot::default(),
            &UpdateActionState::Idle,
        );

        assert_eq!(
            item(&nodes, "st.title"),
            ("Background service v1.1.0 · Up 0s", false)
        );
        assert_eq!(
            item(&nodes, "st.update_pending"),
            (
                "↑ v1.2.0 installed — updating automatically, keeping 2 pending request(s)",
                false,
            )
        );
        assert!(!has_item(&nodes, "st.draining"));
    }

    #[test]
    fn pending_update_reason_tracks_restart_stage() {
        let data = TrayData {
            update_latest: "1.2.0".to_string(),
            pending: true,
            ..Default::default()
        };
        assert_eq!(
            pending_update_text(true, &data, Lang::En),
            "↑ v1.2.0 installed — waiting for the background service to restart…"
        );
        assert_eq!(
            pending_update_text(false, &data, Lang::En),
            "↑ v1.2.0 installed — the updated background service starts on next use"
        );

        let restarting = TrayData {
            draining: true,
            ..data
        };
        assert_eq!(
            pending_update_text(true, &restarting, Lang::Zh),
            "↑ v1.2.0 已安装 — 后台服务正在重启…"
        );
    }

    #[test]
    fn update_errors_are_single_line_and_bounded() {
        let compact = compact_update_error(
            "npm failed\nplease run npm i -g askhuman@latest because this explanation is deliberately long enough to truncate",
        );
        assert!(!compact.contains('\n'));
        assert!(compact.chars().count() <= 73);
        assert!(compact.ends_with('…'));

        let action = UpdateActionState::ApplyFailed(compact.clone());
        let text = update_action_text(&action, Lang::En).unwrap();
        assert_eq!(text, format!("⚠ Update failed: {compact}"));
    }

    #[test]
    fn multiple_integration_updates_are_clickable_and_compact() {
        let updates = vec!["cursor".to_string(), "codex".to_string()];
        let nodes = build_specs(
            TrayStatus::Stopped,
            Lang::En,
            &TrayData::default(),
            &TrayHostSnapshot {
                integration_updates: updates,
                ..Default::default()
            },
            &UpdateActionState::Idle,
        );
        assert_eq!(
            item(&nodes, "integration_updates"),
            ("💡 2 Agent integrations need updates", true)
        );
    }

    #[test]
    fn single_integration_update_names_the_agent() {
        assert_eq!(
            integration_updates_text(&["codex".to_string()], Lang::Zh),
            "💡 Codex 集成需更新"
        );
    }

    #[test]
    fn pending_reply_icon_takes_priority_over_integration_attention() {
        assert_eq!(
            icon_source(false, 0, true, false, false),
            icon_bytes::STOPPED_ATTENTION
        );
        assert_eq!(
            icon_source(true, 0, true, false, false),
            icon_bytes::IDLE_ATTENTION
        );
        assert_eq!(icon_source(true, 1, true, false, false), icon_bytes::ACTIVE);
        assert_eq!(icon_source(true, 0, false, false, false), icon_bytes::IDLE);
    }

    #[test]
    fn away_icon_shows_the_moon_unless_a_question_is_waiting() {
        // The moon outranks the integration reminder, the "?" outranks the moon.
        assert_eq!(
            icon_source(true, 0, false, true, false),
            icon_bytes::IDLE_AWAY
        );
        assert_eq!(
            icon_source(true, 0, true, true, false),
            icon_bytes::IDLE_AWAY
        );
        assert_eq!(icon_source(true, 2, false, true, false), icon_bytes::ACTIVE);
        // A stopped daemon cannot be away.
        assert_eq!(
            icon_source(false, 0, false, true, false),
            icon_bytes::STOPPED
        );
        // The shipped asset decodes like every other tray icon.
        assert!(decode_icon(icon_bytes::IDLE_AWAY, false).is_some());
        assert!(decode_icon(icon_bytes::IDLE_AWAY, true).is_some());
    }

    fn now_ms_u64() -> u64 {
        crate::history::now_ms() as u64
    }

    fn away_snapshot(since_ms: u64) -> crate::daemon::away::AwaySnapshot {
        crate::daemon::away::AwaySnapshot {
            global: Some(crate::daemon::away::GlobalView {
                mute_all: false,
                since_ms,
                note: None,
                replies: 0,
                replies_by_session: Default::default(),
            }),
            ..Default::default()
        }
    }

    fn menu_for(data: &TrayData) -> Vec<Node> {
        build_specs(
            TrayStatus::Running,
            Lang::En,
            data,
            &TrayHostSnapshot {
                lifecycle_any_installed: true,
                ..Default::default()
            },
            &UpdateActionState::Idle,
        )
    }

    fn away_items(nodes: &[Node]) -> &[Node] {
        nodes
            .iter()
            .find_map(|n| match n {
                Node::Submenu { key, children, .. } if key == "away_menu" => {
                    Some(children.as_slice())
                }
                _ => None,
            })
            .expect("away submenu")
    }

    #[test]
    fn tray_sections_start_with_navigation_and_end_with_the_service() {
        let nodes = menu_for(&TrayData {
            active_requests: 1,
            version: "1.2.3".into(),
            agents: vec![ipc::TrayAgentInfo {
                session_id: "one".into(),
                seq: 1,
                kind: "codex".into(),
                title: "Test".into(),
                forked_from_seq: None,
                project_name: "App".into(),
                cwd: None,
                state: "idle".into(),
                can_send: None,
                pending_interject: false,
                focusable: false,
                forkable: false,
                pid: None,
                launch_id: None,
                mode: None,
            }],
            ..Default::default()
        });
        let sections: Vec<Vec<_>> = nodes
            .split(|n| matches!(n, Node::Separator { .. }))
            .map(|s| s.iter().map(Node::key).collect())
            .collect();
        assert_eq!(sections.len(), 6);
        assert_eq!(
            sections[0],
            ["open_settings", "open_history", "open_todos", "open_agents"]
        );
        assert_eq!(sections[1], ["st.pending_count"]);
        assert_eq!(sections[2][0], AGENTS_MENU);
        assert_eq!(sections[3], ["away_menu"]);
        assert_eq!(sections[4], ["check_update"]);
        assert!(sections[5].ends_with(&["st.title", "restart_daemon", "stop_daemon"]));
        assert_eq!(
            item(&nodes, "st.title"),
            ("Background service v1.2.3 · Up 0s", false)
        );

        let stopped = build_specs(
            TrayStatus::Stopped,
            Lang::Zh,
            &TrayData::default(),
            &TrayHostSnapshot::default(),
            &UpdateActionState::Idle,
        );
        assert!(stopped
            .split(|n| matches!(n, Node::Separator { .. }))
            .all(|s| !s.is_empty()));
        assert!(!stopped
            .iter()
            .any(|n| matches!(n.key(), "sep.pending" | "away_menu")));
        assert_eq!(item(&stopped, "st.title"), ("后台服务已停止", false));
        assert_eq!(stopped.last().unwrap().key(), "start_daemon");
    }

    #[test]
    fn tray_menu_offers_to_turn_away_mode_on_when_it_is_off() {
        let nodes = menu_for(&TrayData::default());
        let nodes = away_items(&nodes);
        assert_eq!(
            item(nodes, "away_start"),
            ("Turn On Away Mode (Auto-Reply)", true)
        );
        assert!(!has_item(nodes, "away_end"));
        assert!(!has_item(nodes, "st.away"));
    }

    /// What this crate decides is which file a host writes and which file it reacts to, so that is
    /// what is asserted, with the event a directory watcher reports for the file just written. The
    /// OS watcher itself stays out of the test: nothing bounds how late it delivers (while the whole
    /// suite hammered the disk, FSEvents answered after almost a minute), and a deadline on it only
    /// measures the load of the machine.
    #[test]
    fn setup_changes_reach_the_other_host_without_echoing_or_crossing_instances() {
        use crate::daemon::config_watch::is_file_change;
        use notify::event::{CreateKind, Event, EventKind};

        let instance = tempfile::tempdir().unwrap();
        let other_instance = tempfile::tempdir().unwrap();
        for gui in [false, true] {
            let sender = SetupSignals::for_host(gui);
            let receiver = SetupSignals::for_host(!gui);
            assert_eq!(
                sender.publish, receiver.watch,
                "the receiver watches the sender's file"
            );
            assert_ne!(
                sender.publish, sender.watch,
                "a host never watches the file it writes"
            );

            sender.notify(instance.path()).unwrap();

            let signal = instance.path().join(sender.publish);
            assert!(
                signal.is_file(),
                "the signal is a file in the instance directory"
            );
            let reported = Event::new(EventKind::Create(CreateKind::File)).add_path(signal);
            assert!(
                is_file_change(&reported, receiver.watch),
                "the other host reacts to the signal"
            );
            assert!(
                !is_file_change(&reported, sender.watch),
                "the sender does not react to its own signal"
            );
            assert_eq!(
                std::fs::read_dir(other_instance.path()).unwrap().count(),
                0,
                "a signal only ever lands in the directory it was given"
            );
        }
    }

    fn menu_with_setup_question(lang: Lang, pending: bool) -> Vec<Node> {
        build_specs(
            TrayStatus::Running,
            lang,
            &TrayData {
                ..Default::default()
            },
            &TrayHostSnapshot {
                lifecycle_any_installed: true,
                setup_pending: pending,
                ..Default::default()
            },
            &UpdateActionState::Idle,
        )
    }

    #[test]
    fn tray_offers_the_setup_guide_right_above_settings_only_while_the_agent_question_is_open() {
        let position = |nodes: &[Node], key: &str| {
            nodes.iter().position(|node| match node {
                Node::Item { key: k, .. } | Node::Submenu { key: k, .. } => k == key,
                Node::Separator { .. } => false,
            })
        };
        let open = menu_with_setup_question(Lang::En, true);
        assert_eq!(item(&open, "open_setup"), ("Setup Guide…", true));
        assert_eq!(
            position(&open, "open_setup").map(|index| index + 1),
            position(&open, "open_settings"),
            "the entry sits directly above Settings"
        );
        assert_eq!(
            item(&menu_with_setup_question(Lang::Zh, true), "open_setup"),
            ("设置向导…", true)
        );

        let settled = menu_with_setup_question(Lang::En, false);
        assert!(!has_item(&settled, "open_setup"));
        assert!(has_item(&settled, "open_settings"));
    }

    #[test]
    fn menu_signature_follows_the_setup_question() {
        let signature = |pending| {
            menu_signature(
                TrayStatus::Running,
                Lang::En,
                &TrayData::default(),
                &TrayHostSnapshot {
                    setup_pending: pending,
                    ..Default::default()
                },
                &UpdateActionState::Idle,
            )
        };
        assert_ne!(signature(true), signature(false));
        assert_eq!(signature(true), signature(true));
    }

    #[test]
    fn pause_stays_in_the_existing_submenu_and_never_ends_with_a_peer() {
        let mut a = away_snapshot(now_ms_u64());
        a.global.as_mut().unwrap().mute_all = true;
        let data = TrayData {
            away: Some(a),
            mac_peers: vec![mac_peer("peer", "Studio", true, Some(2))],
            ..Default::default()
        };
        let nodes = menu_for(&data);
        let items = away_items(&nodes);
        assert_eq!(items[0].key(), "resume_local");
        assert_eq!(item(items, "away_end"), ("End Away Mode (Studio)", true));
        assert!(!has_item(items, "st.away"));
        assert!(has_item(
            away_items(&menu_for(&TrayData::default())),
            "pause_local"
        ));
        assert_eq!(
            icon_source(true, 0, false, true, true),
            icon_bytes::IDLE_PAUSED
        );
        assert_eq!(icon_source(true, 1, false, true, true), icon_bytes::ACTIVE);
    }

    #[test]
    fn tray_menu_shows_how_long_away_mode_has_been_on_and_the_way_out() {
        let now = now_ms_u64();
        let nodes = menu_for(&TrayData {
            away: Some(away_snapshot(now - (83 * 60_000 + 5_000))),
            ..Default::default()
        });
        let nodes = away_items(&nodes);
        assert_eq!(
            item(nodes, "st.away"),
            ("☾ Away mode on · for 1 h 23 min", false)
        );
        assert_eq!(item(nodes, "away_end"), ("End Away Mode", true));
        assert!(!has_item(nodes, "away_start"));
    }

    /// A paired Mac; `away_for_min` is how long its away mode has been on (`None` = not away).
    fn mac_peer(
        id: &str,
        name: &str,
        online: bool,
        away_for_min: Option<u64>,
    ) -> ipc::TrayMacPeerInfo {
        ipc::TrayMacPeerInfo {
            host_id: id.into(),
            name: name.into(),
            online,
            receive_paused: false,
            away: away_for_min.is_some(),
            mute_all: false,
            away_since_ms: away_for_min.map(|m| now_ms_u64() - m * 60_000 - 1_000),
        }
    }

    #[test]
    fn tray_opens_the_task_picker_with_only_a_remote_launcher() {
        let mut data = TrayData {
            mac_peers: vec![mac_peer("studio", "Studio", true, None)],
            ..Default::default()
        };
        assert!(has_item(&menu_for(&data), "open_new_task"));
        data.mac_peers[0].online = false;
        assert!(!has_item(&menu_for(&data), "open_new_task"));
    }

    #[test]
    fn tray_lists_every_mac_that_is_away_and_one_way_out_ends_them_all() {
        let nodes = menu_for(&TrayData {
            away: Some(away_snapshot(now_ms_u64() - (83 * 60_000 + 5_000))),
            mac_peers: vec![
                mac_peer("lap", "Laptop", false, Some(190)),
                mac_peer("off", "Office", true, None),
                mac_peer("stu", "Studio", true, Some(65)),
            ],
            ..Default::default()
        });
        let nodes = away_items(&nodes);
        assert_eq!(
            item(nodes, "st.away"),
            ("☾ Away mode on · for 1 h 23 min", false)
        );
        assert_eq!(
            item(nodes, "st.away.mac:stu"),
            ("☾ Studio · away mode on · for 1 h 5 min", false)
        );
        assert_eq!(
            item(nodes, "st.away.mac:lap"),
            (
                "☾ Laptop (offline) · away mode still on · for 3 h 10 min",
                false
            )
        );
        assert!(!has_item(nodes, "st.away.mac:off"));
        // One way out for this Mac and the online Mac that is away; the offline one cannot be
        // reached, so it is not named there and its row stays.
        assert_eq!(
            item(nodes, "away_end"),
            ("End Away Mode (This device + Studio)", true)
        );
        assert!(!has_item(nodes, "away_all_end"));
        assert!(!has_item(nodes, "away_start"));
    }

    #[test]
    fn tray_keeps_prompting_while_only_other_macs_are_away() {
        let studio_only = TrayData {
            mac_peers: vec![mac_peer("stu", "Studio", true, Some(10))],
            ..Default::default()
        };
        let nodes = menu_for(&studio_only);
        let nodes = away_items(&nodes);
        assert!(!has_item(nodes, "st.away"));
        assert!(has_item(nodes, "st.away.mac:stu"));
        assert_eq!(item(nodes, "away_end"), ("End Away Mode (Studio)", true));
        // This Mac is not away: it can still be turned on.
        assert_eq!(
            item(nodes, "away_start"),
            ("Turn On Away Mode (Auto-Reply)", true)
        );
        // The menu bar icon and the tooltip follow any Mac that is away, not only this one.
        assert!(studio_only.any_away() && !studio_only.away_on());

        // An away Mac that is offline cannot be ended from here: its row and the moon stay, the
        // way out does not offer something that cannot work.
        let offline = TrayData {
            mac_peers: vec![mac_peer("stu", "Studio", false, Some(10))],
            ..Default::default()
        };
        let nodes = menu_for(&offline);
        let nodes = away_items(&nodes);
        assert!(has_item(nodes, "st.away.mac:stu"));
        assert!(!has_item(nodes, "away_end"));
        assert!(offline.any_away());

        let nobody = TrayData {
            mac_peers: vec![mac_peer("stu", "Studio", true, None)],
            ..Default::default()
        };
        assert!(!nobody.any_away());
        assert!(!has_item(away_items(&menu_for(&nobody)), "away_end"));
    }

    #[test]
    fn the_way_out_names_what_it_reaches_and_folds_a_long_list() {
        let label = |local: bool, names: &[&str]| {
            away_end_label(
                &TrayData {
                    away: local.then(|| away_snapshot(1_000)),
                    mac_peers: names
                        .iter()
                        .map(|name| mac_peer(name, name, true, Some(1)))
                        .collect(),
                    ..Default::default()
                },
                Lang::Zh,
            )
        };
        assert_eq!(label(true, &[]).as_deref(), Some("结束离开模式"));
        assert_eq!(label(false, &["A"]).as_deref(), Some("结束离开模式（A）"));
        assert_eq!(
            label(true, &["A", "B"]).as_deref(),
            Some("结束离开模式（本机 + A + B）")
        );
        assert_eq!(
            label(true, &["A", "B", "C"]).as_deref(),
            Some("结束离开模式（4 台设备）")
        );
        assert_eq!(label(false, &[]), None);
    }

    #[test]
    fn a_mac_row_without_a_start_time_just_says_it_is_away() {
        let mut peer = mac_peer("stu", "Studio", true, Some(1));
        peer.away_since_ms = None;
        assert_eq!(away_mac_row(&peer, Lang::En), "☾ Studio · away mode on");
        peer.online = false;
        assert_eq!(
            away_mac_row(&peer, Lang::Zh),
            "☾ Studio（离线）· 仍在离开模式"
        );
    }

    #[test]
    fn menu_signature_follows_how_long_another_mac_has_been_away() {
        let signature = |minutes| {
            menu_signature(
                TrayStatus::Running,
                Lang::En,
                &TrayData {
                    mac_peers: vec![mac_peer("stu", "Studio", true, Some(minutes))],
                    ..Default::default()
                },
                &TrayHostSnapshot::default(),
                &UpdateActionState::Idle,
            )
        };
        assert_eq!(signature(5), signature(5));
        assert_ne!(signature(5), signature(6));
    }

    #[test]
    fn away_issues_name_the_macs_that_were_not_reached() {
        use ipc::AwayResult;
        let peers = vec![
            mac_peer("stu", "Studio", true, Some(1)),
            mac_peer("lap", "Laptop", false, Some(1)),
        ];
        let mut results = std::collections::BTreeMap::new();
        results.insert(
            "local".to_string(),
            AwayResult::Applied(serde_json::json!({})),
        );
        results.insert("stu".to_string(), AwayResult::Failed("no ack".into()));
        results.insert("lap".to_string(), AwayResult::Offline);
        // A Mac that has since been unpaired is still named by its id.
        results.insert("gone".to_string(), AwayResult::Offline);
        assert_eq!(
            away_issues(&results, &peers, Lang::En),
            ["gone (offline)", "Laptop (offline)", "Studio: no ack"]
        );
        assert_eq!(
            away_issues(&results, &peers, Lang::Zh),
            ["gone（离线）", "Laptop（离线）", "Studio: no ack"]
        );
        results.insert("local".to_string(), AwayResult::Failed("busy".into()));
        assert!(away_issues(&results, &peers, Lang::En).contains(&"This device: busy".to_string()));
        let applied: std::collections::BTreeMap<_, _> = [(
            "local".to_string(),
            AwayResult::Applied(serde_json::json!({})),
        )]
        .into();
        assert!(away_issues(&applied, &peers, Lang::En).is_empty());
    }

    #[test]
    fn away_duration_is_told_to_the_minute() {
        let now = now_ms_u64();
        assert_eq!(fmt_away_for(now - 5_000, Lang::En), "just now");
        assert_eq!(fmt_away_for(now - 5_000, Lang::Zh), "刚刚开启");
        assert_eq!(fmt_away_for(now - 7 * 60_000 - 1, Lang::En), "for 7 min");
        assert_eq!(fmt_away_for(now - 7 * 60_000 - 1, Lang::Zh), "已 7 分");
        assert_eq!(
            fmt_away_for(now - 125 * 60_000 - 1, Lang::Zh),
            "已 2 小时 5 分"
        );
    }

    #[test]
    fn tray_message_actions_follow_capability_and_legacy_state() {
        for (state, can_send, send, ask) in [
            ("idle", Some(true), true, false),
            ("working", Some(true), true, true),
            ("working", Some(false), false, false),
            ("working", None, true, true),
            ("idle", None, false, false),
        ] {
            let nodes = menu_for(&tray_message_data(state, can_send));
            let children = agent_submenu(&nodes);
            assert_eq!(has_item(children, "ij:s1"), send, "{state} {can_send:?}");
            assert_eq!(has_item(children, "ijask:s1"), ask, "{state} {can_send:?}");
        }
    }

    fn tray_test_agent() -> ipc::TrayAgentInfo {
        ipc::TrayAgentInfo {
            session_id: "s1".to_string(),
            seq: 1,
            kind: "claude".to_string(),
            title: "t".to_string(),
            forked_from_seq: None,
            project_name: "p".to_string(),
            cwd: None,
            state: "idle".to_string(),
            can_send: None,
            pending_interject: false,
            focusable: false,
            forkable: false,
            pid: None,
            launch_id: None,
            mode: None,
        }
    }

    fn agent_submenu(nodes: &[Node]) -> &[Node] {
        nodes
            .iter()
            .find_map(|node| match node {
                Node::Submenu { key, children, .. } if key == "agents_menu" => {
                    children.iter().find_map(|child| match child {
                        Node::Submenu { key, children, .. } if key == "agent:s1" => Some(children),
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("agent submenu")
    }

    fn tray_message_data(state: &str, can_send: Option<bool>) -> TrayData {
        TrayData {
            agents: vec![ipc::TrayAgentInfo {
                state: state.into(),
                can_send,
                ..tray_test_agent()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn menu_signature_tracks_idle_send_capability() {
        let sig = |can| {
            menu_signature(
                TrayStatus::Running,
                Lang::En,
                &tray_message_data("idle", Some(can)),
                &TrayHostSnapshot::default(),
                &UpdateActionState::Idle,
            )
        };
        assert_ne!(sig(false), sig(true));
    }

    #[test]
    fn each_agent_gets_the_two_session_switches_with_a_mark_when_on() {
        let agent = |mode: Option<&str>| ipc::TrayAgentInfo {
            mode: mode.map(str::to_string),
            ..tray_test_agent()
        };
        let submenu_items = |nodes: &[Node]| -> Vec<(String, String)> {
            agent_submenu(nodes)
                .iter()
                .filter_map(|node| match node {
                    Node::Item { key, text, .. } if key.starts_with("awayset:") => {
                        Some((key.clone(), text.clone()))
                    }
                    _ => None,
                })
                .collect()
        };

        // Nothing set: both off; a click asks for away / mute.
        let plain = menu_for(&TrayData {
            agents: vec![agent(None)],
            ..Default::default()
        });
        assert_eq!(
            submenu_items(&plain),
            vec![
                (
                    "awayset:away:s1".to_string(),
                    "Away Mode (This Session)".to_string()
                ),
                (
                    "awayset:mute:s1".to_string(),
                    "Stop Using AskHuman (This Session)".to_string()
                ),
            ]
        );

        // Muted: the second switch is marked and a click lifts the mute.
        let muted = menu_for(&TrayData {
            agents: vec![agent(Some("mute"))],
            ..Default::default()
        });
        assert_eq!(
            submenu_items(&muted)[1],
            (
                "awayset:follow:s1".to_string(),
                "✓ Stop Using AskHuman (This Session)".to_string()
            )
        );

        // Away for everyone: this session is away too and a click opts it out.
        let global = menu_for(&TrayData {
            agents: vec![agent(None)],
            away: Some(away_snapshot(0)),
            ..Default::default()
        });
        assert_eq!(
            submenu_items(&global)[0],
            (
                "awayset:normal:s1".to_string(),
                "✓ Away Mode (This Session)".to_string()
            )
        );
    }

    #[test]
    fn session_switches_always_ask_for_the_opposite_of_what_is_shown() {
        let t = agent_toggles;
        // Follows a switch that is off.
        assert_eq!(
            t(None, false),
            AgentToggles {
                away_on: false,
                away_click: "away",
                mute_on: false,
                mute_click: "mute"
            }
        );
        // Away for this session only: a click drops it.
        assert_eq!(t(Some("away"), false).away_click, "follow");
        assert!(t(Some("away"), false).away_on);
        // Away for everyone: a session that follows it is away; a click opts it out ...
        assert!(t(None, true).away_on);
        assert_eq!(t(None, true).away_click, "normal");
        // ... and an opted-out session is not away; a click makes it follow again.
        assert!(!t(Some("normal"), true).away_on);
        assert_eq!(t(Some("normal"), true).away_click, "follow");
        // A session of its own that is also away for everyone opts out the same way.
        assert_eq!(t(Some("away"), true).away_click, "normal");
        // Mute is independent of the global switch and is lifted by following it again.
        assert!(t(Some("mute"), true).mute_on);
        assert_eq!(t(Some("mute"), true).mute_click, "follow");
        assert!(!t(Some("mute"), true).away_on);
        assert_eq!(t(Some("mute"), false).away_click, "away");
    }

    #[test]
    fn menu_signature_follows_the_away_state() {
        let sig = |data: &TrayData| {
            menu_signature(
                TrayStatus::Running,
                Lang::En,
                data,
                &TrayHostSnapshot {
                    lifecycle_any_installed: true,
                    ..Default::default()
                },
                &UpdateActionState::Idle,
            )
        };
        let plain = TrayData {
            ..Default::default()
        };
        let away = TrayData {
            away: Some(away_snapshot(now_ms_u64())),
            ..plain.clone()
        };
        assert_ne!(sig(&plain), sig(&away));
        // A session's own setting changes the menu too.
        let mut agent = ipc::TrayAgentInfo {
            session_id: "s1".to_string(),
            seq: 1,
            kind: "claude".to_string(),
            title: String::new(),
            forked_from_seq: None,
            project_name: String::new(),
            cwd: None,
            state: "idle".to_string(),
            can_send: None,
            pending_interject: false,
            focusable: false,
            forkable: false,
            pid: None,
            launch_id: None,
            mode: None,
        };
        let a = TrayData {
            agents: vec![agent.clone()],
            ..plain.clone()
        };
        agent.mode = Some("mute".to_string());
        let b = TrayData {
            agents: vec![agent],
            ..plain
        };
        assert_ne!(sig(&a), sig(&b));
    }

    #[test]
    fn windows_tray_compaction_trims_and_centers_rectangular_artwork() {
        let mut rgba = vec![0; 8 * 6 * 4];
        for y in 2..4 {
            for x in 2..6 {
                rgba[(y * 8 + x) * 4 + 3] = 255;
            }
        }

        let compact = compact_windows_tray_icon(Image::new_owned(rgba, 8, 6));
        assert_eq!((compact.width(), compact.height()), (6, 6));

        let alpha = |x: usize, y: usize| compact.rgba()[(y * 6 + x) * 4 + 3];
        assert_eq!(alpha(0, 2), 0);
        assert_eq!(alpha(1, 2), 255);
        assert_eq!(alpha(4, 3), 255);
        assert_eq!(alpha(5, 3), 0);
    }

    #[test]
    fn windows_tray_compaction_enlarges_the_shipped_artwork_canvas_share() {
        let idle = Image::from_bytes(icon_bytes::IDLE).unwrap();
        assert_eq!((idle.width(), idle.height()), (48, 36));

        let compact = compact_windows_tray_icon(idle);
        assert_eq!((compact.width(), compact.height()), (38, 38));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn non_windows_tray_decode_preserves_the_designed_canvas() {
        let idle = decode_icon(icon_bytes::IDLE, false).unwrap();
        assert_eq!((idle.width(), idle.height()), (48, 36));
    }

    #[test]
    fn invert_tray_icon_ink_inverts_black_to_white_and_preserves_alpha() {
        let mut rgba = vec![0; 4 * 4 * 4];
        // pixel 0: transparent [0, 0, 0, 0]
        // pixel 1: solid black ink [0, 0, 0, 255]
        rgba[4] = 0;
        rgba[5] = 0;
        rgba[6] = 0;
        rgba[7] = 255;
        // pixel 2: anti-aliased black edge [0, 0, 0, 128]
        rgba[8] = 0;
        rgba[9] = 0;
        rgba[10] = 0;
        rgba[11] = 128;

        let original = Image::new_owned(rgba.clone(), 4, 4);
        let inverted = invert_tray_icon_ink(original);

        let inv_rgba = inverted.rgba();
        // pixel 0 stays transparent
        assert_eq!(&inv_rgba[0..4], &[0, 0, 0, 0]);
        // pixel 1 becomes solid white [255, 255, 255, 255]
        assert_eq!(&inv_rgba[4..8], &[255, 255, 255, 255]);
        // pixel 2 becomes white with preserved alpha [255, 255, 255, 128]
        assert_eq!(&inv_rgba[8..12], &[255, 255, 255, 128]);

        // Symmetric check: inverting again restores original
        let restored = invert_tray_icon_ink(inverted);
        assert_eq!(restored.rgba(), rgba.as_slice());
    }

    #[test]
    fn windows_light_theme_dword_zero_means_dark_taskbar() {
        assert!(parse_windows_light_theme_dword(0));
        assert!(!parse_windows_light_theme_dword(1));
        assert!(!parse_windows_light_theme_dword(2));
    }

    #[test]
    fn gnome_dark_top_bar_detection_matches_standard_gnome_and_excludes_light_panel_variants() {
        // Standard GNOME Shell sessions have a dark top bar regardless of light/dark preference.
        assert!(is_gnome_dark_top_bar_env(Some("GNOME"), None));
        assert!(is_gnome_dark_top_bar_env(
            Some("ubuntu:GNOME"),
            Some("ubuntu")
        ));
        assert!(is_gnome_dark_top_bar_env(Some("pop:GNOME"), Some("pop")));
        assert!(is_gnome_dark_top_bar_env(None, Some("gnome")));

        // Variants that use a light panel in light mode or their own panel styling must fall
        // through to XDG portal detection rather than forcing dark-bar ink.
        assert!(!is_gnome_dark_top_bar_env(
            Some("GNOME-Classic:GNOME"),
            Some("gnome-classic")
        ));
        assert!(!is_gnome_dark_top_bar_env(
            Some("GNOME-Flashback:GNOME"),
            Some("gnome-flashback-metacity")
        ));
        assert!(!is_gnome_dark_top_bar_env(
            Some("Budgie:GNOME"),
            Some("budgie-desktop")
        ));

        // Other desktops/compositors use XDG portal detection.
        assert!(!is_gnome_dark_top_bar_env(
            Some("Hyprland"),
            Some("Hyprland")
        ));
        assert!(!is_gnome_dark_top_bar_env(Some("sway"), Some("sway")));
        assert!(!is_gnome_dark_top_bar_env(Some("KDE"), Some("plasma")));
        assert!(!is_gnome_dark_top_bar_env(None, None));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn decode_icon_inverts_ink_for_dark_theme() {
        let light_img = decode_icon(icon_bytes::IDLE, false).unwrap();
        let dark_img = decode_icon(icon_bytes::IDLE, true).unwrap();

        assert_eq!(light_img.width(), dark_img.width());
        assert_eq!(light_img.height(), dark_img.height());

        let mut checked = false;
        for (l, d) in light_img
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dark_img.rgba().as_chunks::<4>().0)
        {
            assert_eq!(l[3], d[3], "alpha channel must match");
            if l[3] == 255 {
                assert_eq!(&l[0..3], &[0, 0, 0], "light mode ink should be black");
                assert_eq!(&d[0..3], &[255, 255, 255], "dark mode ink should be white");
                checked = true;
            }
        }
        assert!(checked, "should have checked at least one opaque pixel");
    }

    #[test]
    fn menu_signature_changes_when_tray_appearance_flips() {
        let sig_light = menu_signature(
            TrayStatus::Running,
            Lang::En,
            &TrayData::default(),
            &TrayHostSnapshot::default(),
            &UpdateActionState::Idle,
        );
        let sig_dark = menu_signature(
            TrayStatus::Running,
            Lang::En,
            &TrayData::default(),
            &TrayHostSnapshot {
                dark_tray: true,
                ..Default::default()
            },
            &UpdateActionState::Idle,
        );
        assert_ne!(sig_light, sig_dark);
    }

    #[test]
    fn tray_mac_peers_use_stable_host_ids_across_rename_pause_and_offline() {
        let base = TrayData {
            active_requests: 1,
            pending_requests: vec![ipc::PendingRequestInfo {
                id: "remote/ui-1".into(),
                preview: "deploy?".into(),
                escalated: false,
                agent_kind: Some("claude".into()),
                agent_ask: false,
                host_id: Some("mac-a".into()),
                host_name: Some("Studio Mac".into()),
            }],
            mac_peers: vec![
                ipc::TrayMacPeerInfo {
                    host_id: "mac-a".into(),
                    name: "Studio Mac".into(),
                    online: true,
                    receive_paused: false,
                    away: false,
                    mute_all: false,
                    away_since_ms: None,
                },
                ipc::TrayMacPeerInfo {
                    host_id: "mac-b".into(),
                    name: "Laptop Mac".into(),
                    online: false,
                    receive_paused: true,
                    away: false,
                    mute_all: false,
                    away_since_ms: None,
                },
            ],
            ..TrayData::default()
        };
        let renamed = TrayData {
            mac_peers: vec![
                ipc::TrayMacPeerInfo {
                    host_id: "mac-a".into(),
                    name: "Home Studio".into(),
                    online: true,
                    receive_paused: true,
                    away: true,
                    mute_all: false,
                    away_since_ms: Some(now_ms_u64() - 5_000),
                },
                base.mac_peers[1].clone(),
            ],
            ..base.clone()
        };

        let sig_a = menu_signature(
            TrayStatus::Running,
            Lang::En,
            &base,
            &TrayHostSnapshot::default(),
            &UpdateActionState::Idle,
        );
        let sig_b = menu_signature(
            TrayStatus::Running,
            Lang::En,
            &renamed,
            &TrayHostSnapshot::default(),
            &UpdateActionState::Idle,
        );
        assert_ne!(sig_a, sig_b);

        let nodes_a = menu_for(&base);
        let nodes_b = menu_for(&renamed);
        let find_sub = |nodes: &[Node], key: &str| {
            nodes.iter().find_map(|n| match n {
                Node::Submenu {
                    key: k,
                    text,
                    children,
                    ..
                } if k == key => Some((text.clone(), children.clone())),
                _ => None,
            })
        };
        let (_, pending_items) = find_sub(&nodes_a, "st.pending_menu").expect("pending submenu");
        assert!(matches!(
            &pending_items[0],
            Node::Item { key, text, enabled: true }
                if key == "focus_req:remote/ui-1" && text == "[Studio Mac] deploy?"
        ));

        let (title_a, peers_a) = find_sub(&nodes_a, "mac_peers_menu").expect("macs submenu");
        let (_, peers_b) = find_sub(&nodes_b, "mac_peers_menu").expect("macs submenu after rename");
        assert_eq!(title_a, "Linked devices (1/2)");
        // Same stable host_id key before and after rename/pause/away!
        let peer_a = find_sub(&peers_a, "mac_peer:mac-a").expect("mac-a before");
        let peer_b = find_sub(&peers_b, "mac_peer:mac-a").expect("mac-a after");
        assert!(peer_a.0.contains("Studio Mac"));
        assert!(peer_b.0.contains("Home Studio"));
        assert!(peer_b.0.contains("Paused"));
        // Offline peer disables its per-Mac Away action.
        let offline = find_sub(&peers_a, "mac_peer:mac-b").expect("mac-b offline");
        assert!(matches!(
            &offline.1[1],
            Node::Item { key, enabled: false, .. } if key == "mac_away:start:mac-b"
        ));
        // Mixed Away state (mac-a away, local not away): the bulk "turn on" stays, and the way out
        // is the single "End Away Mode" that names the Mac it reaches (no separate bulk end).
        let (title, actions) = find_sub(&nodes_b, "away_menu").expect("away submenu");
        assert_eq!(title, "☾ Away Mode On");
        assert!(has_item(&actions, "away_start"));
        assert!(has_item(&actions, "away_all_start"));
        assert!(!has_item(&actions, "away_all_end"));
        assert_eq!(
            item(&actions, "away_end"),
            ("End Away Mode (Home Studio)", true)
        );
    }

    #[test]
    fn hosted_labels_include_all_auxiliary_windows_and_exclude_overlays() {
        for label in [
            "settings",
            "history",
            "agents",
            "todos",
            "fork-task",
            "setup",
            "interject-0123456789abcdef",
        ] {
            assert!(is_hosted_label(label), "expected hosted label: {label}");
        }
        assert!(!is_hosted_label("popup"));
        assert!(!is_hosted_label(crate::app::away_capsule::LABEL));
        assert!(!is_hosted_label("unknown"));
    }

    #[test]
    fn pin_above_popup_requires_setting_live_daemon_and_active_requests() {
        assert!(should_pin_above_popup_for(true, true, 1));
        assert!(should_pin_above_popup_for(true, true, 3));
        assert!(!should_pin_above_popup_for(true, true, 0));
        assert!(!should_pin_above_popup_for(true, false, 1));
        assert!(!should_pin_above_popup_for(false, true, 1));
        assert!(!should_pin_above_popup_for(false, false, 0));
    }

    #[test]
    fn pinned_windows_track_pin_unpin_close_and_idle_drain() {
        let mut pinned = PinnedWindows::default();
        assert!(pinned.is_empty());

        pinned.set("settings", true);
        pinned.set("history", true);
        assert!(!pinned.is_empty());

        // Reusing a window with pin_above_popup = false clears its pinned state.
        pinned.set("history", false);
        assert!(pinned.drain_if_unpinned(true).is_empty());

        // Closing a window drops it before any idle drain.
        let open: std::collections::HashSet<String> = ["agents".to_string()].into_iter().collect();
        pinned.retain_open(&open);
        assert!(pinned.is_empty());

        // Draining when no floating popup remains yields every pinned window once.
        pinned.set("settings", true);
        pinned.set("fork-task", true);
        let mut drained = pinned.drain_if_unpinned(false);
        drained.sort();
        assert_eq!(drained, vec!["fork-task", "settings"]);
        assert!(pinned.is_empty());
        assert!(pinned.drain_if_unpinned(false).is_empty());
    }

    #[test]
    fn config_change_promotes_focused_windows_only_on_false_to_true_toggle() {
        assert!(should_promote_focused_on_config_change(
            false, true, true, 1
        ));
        // Unrelated config save while alwaysOnTop was already enabled must not promote.
        assert!(!should_promote_focused_on_config_change(
            true, true, true, 1
        ));
        assert!(!should_promote_focused_on_config_change(
            true, false, true, 1
        ));
        assert!(!should_promote_focused_on_config_change(
            false, true, true, 0
        ));
        assert!(!should_promote_focused_on_config_change(
            false, true, false, 1
        ));
    }

    #[test]
    fn interject_window_label_matches_local_and_remote_targets() {
        let local = crate::app::interject_window_label("sess-1", None);
        let remote = crate::app::interject_window_label("sess-1", Some("mac-a"));
        assert!(is_hosted_label(&local));
        assert!(is_hosted_label(&remote));
        assert_ne!(local, remote);
        assert_eq!(local, crate::gui_host::interject_label("sess-1"));
        assert_eq!(remote, crate::gui_host::interject_label("mac-a/sess-1"));
    }

    #[test]
    fn tray_shows_reload_popup_only_when_adopted_and_reloadable() {
        let mut data = TrayData {
            version: "0.20.0".into(),
            ..TrayData::default()
        };
        let has_reload = |up: bool, d: &TrayData| {
            build_specs(
                if up {
                    TrayStatus::Running
                } else {
                    TrayStatus::Stopped
                },
                Lang::En,
                d,
                &TrayHostSnapshot::default(),
                &UpdateActionState::Idle,
            )
            .iter()
            .any(|node| matches!(node, Node::Item { key, .. } if key == "reload_popup_host"))
        };
        let sig = |d: &TrayData| {
            menu_signature(
                TrayStatus::Running,
                Lang::En,
                d,
                &TrayHostSnapshot::default(),
                &UpdateActionState::Idle,
            )
        };
        assert!(!has_reload(true, &data));
        let sig_before = sig(&data);

        // Older pre-feature adopted host must not advertise lossless tray reload.
        data.popup_host_adopted = true;
        data.popup_host_reloadable = false;
        assert!(!has_reload(true, &data));

        // Reloadable adopted host exposes the menu item and changes the menu signature.
        data.popup_host_reloadable = true;
        assert!(has_reload(true, &data));
        assert!(!has_reload(false, &data));
        assert_ne!(sig_before, sig(&data));
    }
}
