//! Tauri runtime for daemon-backed popups and shared desktop windows.

mod agent_refs_watch;
pub mod app_menu;
pub mod attachment_owner;
pub mod away_capsule;
pub mod confirm_coordinator;
pub mod coordinator;
pub(crate) mod desktop_connection;
pub mod gui_host;
mod inbox_flight;
mod inbox_mini_geometry;
mod inbox_peek;
pub mod inbox_window;
mod inbox_zorder;
mod invoke;
pub mod linked_files;
#[cfg(target_os = "linux")]
mod linux_dpi;
pub mod macos_notify;
pub mod macos_titlebar_drag;
pub mod popup_activation;
pub(crate) mod popup_canvas;
pub mod popup_draft;
mod popup_drag_front;
mod popup_gesture;
pub mod popup_inbox;
pub mod popup_inbox_geometry;
mod popup_navigation;
pub mod popup_preview;
pub mod popup_preview_actions;
pub(crate) mod popup_preview_geometry;
mod popup_recovery;
pub mod popup_reload;
pub mod popup_remote;
mod popup_scroll_phase;
pub(crate) mod popup_size;
pub(crate) mod popup_title;
pub mod popup_transition;
mod session_exit;
mod session_marks_watch;
pub mod terminal_gate;
pub mod tray_menu;

use crate::cli::{image_writer, output};
use crate::config::{AppConfig, ThemeMode, WindowEffect};
use crate::dingtalk::client::DingTalkClient;
use crate::feishu::client::FeishuClient;
use crate::i18n::{self, Lang};
use crate::models::{AskRequest, ChannelAction, ChannelResult, InteractionRequest};
use crate::slack::client::SlackClient;
use crate::telegram::TelegramClient;
use popup_size::AuxWindow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
#[cfg(target_os = "macos")]
use tauri::window::{Effect, EffectState, EffectsBuilder};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// 运行时只读状态：供 popup_init 拉取请求内容与主题。
pub struct AppState {
    pub caller_cwd: Option<String>,
    pub interaction: InteractionRequest,
    /// Native edit intent used only by the local permission popup.
    pub popup_edit: Option<Box<crate::permission_diff::PermissionEditIntent>>,
    pub config: AppConfig,
    /// Source shown in the popup title. Popup helpers receive it from the daemon; standalone
    /// desktop windows derive it from the current process.
    pub source: String,
    /// Project key used for reply history and default filtering. Popup helpers receive it from
    /// the daemon; standalone desktop windows derive it from the current process.
    pub project: String,
    /// 发起本次提问的 agent 家族（claude/codex/cursor/grok），仅弹窗（Daemon 上送）有值；其它窗口为 None。
    pub agent_kind: Option<String>,
    /// Native Agent session used by reply-history filtering. This is independent from whether the
    /// session is currently tracked by AgentRegistry.
    pub agent_session_id: Option<String>,
    /// Mutable enrichment for the one request owned by an independent popup.
    pub agent_session_title: std::sync::Mutex<Option<String>>,
    /// MCP process fallback used only when no native Agent session is available.
    pub mcp_instance_id: Option<String>,
    /// 发起本次提问的 agent 进程 pid，仅弹窗（Daemon 上送）有值；用于「聚焦终端」与终端可激活性判断。
    pub agent_pid: Option<u32>,
    /// 已严格匹配到 AgentRegistry 活动记录的会话 ID。仅用于弹窗打开并定位 Agent 状态窗口。
    pub agent_console_session_id: Option<String>,
    /// Question creation time in epoch milliseconds. Popup helpers receive it in `Show`; other
    /// desktop windows do not use it and set it to zero.
    pub created_at_ms: u64,
}

#[derive(Clone, Copy)]
enum View {
    Popup,
    PopupInbox,
    Settings,
    /// 独立历史窗口；`all` 为 true 时默认展示全部项目。
    History {
        all: bool,
    },
    /// 独立项目待办窗口（`AskHuman --todos`）；预选项目取自 `AppState.project`。
    Todos,
    /// Agent status window, updated from daemon snapshots.
    Agents,
    /// 统一 GUI 宿主（菜单栏托盘 + 各窗口单实例，spec D2）：无初始窗口，常驻事件循环。
    GuiHost,
}

/// GUI Helper 模式下，弹窗 ↔ Daemon 的 IPC 接线（由 `run_gui_helper` 建好后传入 `launch`）。
pub struct PopupIpc {
    pub recoverable: bool,
    pub host: Option<(u64, bool)>,
    /// One-shot draft/view snapshot loaded at startup after an explicit reload handoff.
    pub reload_handoff: Option<popup_reload::LoadedHandoff>,
    /// 向 Daemon 发送 `answer` 等消息（写任务已在 `run_gui_helper` 中起好）。
    pub gui_tx: tokio::sync::mpsc::UnboundedSender<crate::ipc::ClientMsg>,
    /// Daemon 分配的 request_id（回带在 `answer` 中）。预热（warm）模式领用前为空，收到 `Show` 时填入。
    pub request_id: String,
    /// 读取 Daemon → GUI 的消息流（cancel / 连接断开 / 预热模式下的首条 `Show` 领用）。
    pub reader: std::pin::Pin<Box<dyn tokio::io::AsyncBufRead + Send>>,
    /// 方案6 预热模式：true 表示本进程是「热弹窗」——建窗后隐藏待命、不带请求，由首条 `Show` 领用上屏。
    pub warm: bool,
}

/// 方案6 预热弹窗的「领用槽」：热进程建窗挂载后停在待命态（`show=None`）；daemon 发来 `Show` 即填入，
/// 前端经 `popup_init` 读到后渲染、绘制完成才 `show()`。仅预热弹窗进程 manage 本状态。
pub struct WarmPopup {
    pub show: std::sync::Mutex<Option<crate::ipc::ShowPayload>>,
    pub finalized: AtomicBool,
}

/// Bridges popup submissions and cancellations back to the daemon over IPC.
/// Every product popup uses this bridge; there is no single-process data path.
pub struct GuiBridge {
    recoverable: bool,
    pending: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<Result<(), String>>>>,
    tx: tokio::sync::mpsc::UnboundedSender<crate::ipc::ClientMsg>,
    /// Daemon 分配的 request_id（回带在 `answer` 中）。预热弹窗领用前为空，收到 `Show` 时由 reader 循环填入，
    /// 故用内部可变。
    request_id: std::sync::Mutex<String>,
    /// 仅投递一次（发送/取消互斥，去重）。
    done: AtomicBool,
    /// Content/native window readiness is reported exactly once.
    ready_sent: AtomicBool,
    /// Daemon presentation authorization is applied exactly once.
    presented: AtomicBool,
    app: tauri::AppHandle,
}

impl GuiBridge {
    pub async fn submit(&self, message: crate::ipc::ClientMsg) -> Result<(), String> {
        if !self.recoverable {
            self.terminal(message);
            return Ok(());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if self.done.load(Ordering::SeqCst) || pending.is_some() {
                return Err("popup answer is already being sent".into());
            }
            *pending = Some(tx);
        }
        if self.tx.send(message).is_err() {
            self.pending.lock().unwrap().take();
            return Err("popup daemon connection is unavailable".into());
        }
        rx.await
            .map_err(|_| "popup answer connection closed".to_string())?
    }

    fn acknowledge(&self, error: Option<String>) {
        let result = error.map_or(Ok(()), Err);
        let accepted = result.is_ok();
        if let Some(reply) = self.pending.lock().unwrap().take() {
            let _ = reply.send(result);
        }
        if accepted {
            self.dismiss_from_daemon();
        }
    }

    /// 预热弹窗领用时回填 request_id（仅一次）。
    pub fn set_request_id(&self, id: String) {
        if let Ok(mut g) = self.request_id.lock() {
            *g = id;
        }
    }

    fn terminal(&self, message: crate::ipc::ClientMsg) {
        if self.recoverable {
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = app.state::<GuiBridge>().submit(message).await;
            });
            return;
        }
        if self.done.swap(true, Ordering::SeqCst) {
            crate::daemon::lifecycle::log_runtime_event(
                "popup_helper",
                "terminal_ignored_already_done",
                Some(&self.request_id()),
            );
            return;
        }
        let action = match &message {
            crate::ipc::ClientMsg::Answer {
                action: ChannelAction::Cancel,
                ..
            } => "terminal_cancel",
            crate::ipc::ClientMsg::Answer { .. } => "terminal_answer",
            crate::ipc::ClientMsg::ConfirmAnswer { .. } => "terminal_confirm_answer",
            _ => "terminal_other",
        };
        let request_id = self.request_id();
        let sent = self.tx.send(message).is_ok();
        crate::daemon::lifecycle::log_runtime_event(
            "popup_helper",
            if sent { action } else { "terminal_send_failed" },
            Some(&request_id),
        );
        // Close immediately for responsive visual feedback; the daemon closes IPC after channel
        // finalizers complete, and the bounded safety timer handles a lost acknowledgement.
        if let Some(w) = self.app.get_webview_window("popup") {
            let _ = w.close();
        }
        // 安全网：正常情况下 Daemon 收到答复后关闭连接 → reader EOF → 退出；
        // 万一 Daemon 无响应，到时也主动退出，避免弹窗进程悬挂。
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            app.exit(0);
        });
    }

    pub fn dismiss_from_daemon(&self) {
        if let Some(reply) = self.pending.lock().unwrap().take() {
            let _ = reply.send(Ok(()));
        }
        self.done.store(true, Ordering::SeqCst);
        if let Some(window) = self.app.get_webview_window("popup") {
            let _ = window.close();
        } else {
            self.send_popup_dismissed();
        }
    }

    pub fn send_popup_ready(&self, window_number: Option<i64>) {
        if self.ready_sent.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.tx.send(crate::ipc::ClientMsg::PopupReady {
            request_id: self.request_id(),
            window_number,
        });
    }

    pub fn send_popup_focused(&self) {
        if !self.ready_sent.load(Ordering::SeqCst) || self.is_done() {
            return;
        }
        let _ = self.tx.send(crate::ipc::ClientMsg::PopupFocused {
            request_id: self.request_id(),
        });
    }

    pub fn send_popup_dismissed(&self) {
        if !self.ready_sent.load(Ordering::SeqCst) {
            crate::daemon::lifecycle::log_runtime_event(
                "popup_helper",
                "dismissed_skipped_not_ready",
                Some(&self.request_id()),
            );
            return;
        }
        let request_id = self.request_id();
        let sent = self
            .tx
            .send(crate::ipc::ClientMsg::PopupDismissed {
                request_id: request_id.clone(),
            })
            .is_ok();
        crate::daemon::lifecycle::log_runtime_event(
            "popup_helper",
            if sent {
                "dismissed_sent"
            } else {
                "dismissed_send_failed"
            },
            Some(&request_id),
        );
    }

    /// A destroyed native popup is terminal even when the frontend never submitted an action.
    /// This covers platform/window-manager destruction paths that bypass CloseRequested. If an
    /// answer was already sent, only acknowledge dismissal so the daemon can release focus.
    pub fn popup_destroyed(&self) {
        let request_id = self.request_id();
        if self.done.load(Ordering::SeqCst) {
            crate::daemon::lifecycle::log_runtime_event(
                "popup_helper",
                "destroyed_after_terminal",
                Some(&request_id),
            );
            self.send_popup_dismissed();
            return;
        }
        crate::daemon::lifecycle::log_runtime_event(
            "popup_helper",
            "destroyed_without_terminal",
            Some(&request_id),
        );
        self.terminal(crate::ipc::ClientMsg::Answer {
            request_id,
            action: ChannelAction::Cancel,
            answers: Vec::new(),
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        });
    }

    fn begin_presentation(&self) -> bool {
        !self.presented.swap(true, Ordering::SeqCst)
    }

    /// 取消（关窗 / Cmd+Q）。
    pub fn send_cancel(&self) {
        self.terminal(crate::ipc::ClientMsg::Answer {
            request_id: self.request_id(),
            action: ChannelAction::Cancel,
            answers: Vec::new(),
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        });
    }

    pub fn send_confirm_ready(&self) {
        if !self.done.load(Ordering::SeqCst) {
            let _ = self.tx.send(crate::ipc::ClientMsg::ConfirmReady {
                request_id: self.request_id(),
            });
        }
    }

    pub(crate) fn request_id(&self) -> String {
        self.request_id
            .lock()
            .map(|id| id.clone())
            .unwrap_or_default()
    }

    /// 是否已进入收尾（已提交/取消）：关窗事件据此放行，避免拦截导致无法真正关窗。
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

// Windows and Linux place background popups themselves; macOS orders the native window instead.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn cascade_popup_position(win: &tauri::WebviewWindow, cascade_index: u32) {
    if cascade_index == 0 {
        return;
    }
    let (Ok(position), Ok(size), Ok(scale), Ok(Some(monitor))) = (
        win.outer_position(),
        win.outer_size(),
        win.scale_factor(),
        win.current_monitor(),
    ) else {
        return;
    };
    let step = (24.0 * scale).round().max(1.0) as i32;
    let monitor_position = monitor.position();
    let monitor_size = monitor.size();
    let max_x = monitor_position
        .x
        .saturating_add(monitor_size.width.saturating_sub(size.width) as i32);
    let max_y = monitor_position
        .y
        .saturating_add(monitor_size.height.saturating_sub(size.height) as i32);
    let slots_x = max_x.saturating_sub(position.x).max(0) / step;
    let slots_y = max_y.saturating_sub(position.y).max(0) / step;
    let slots = slots_x.min(slots_y);
    let slot = if slots > 0 {
        ((cascade_index.saturating_sub(1) % slots as u32) + 1) as i32
    } else {
        0
    };
    let _ = win.set_position(tauri::PhysicalPosition::new(
        position.x.saturating_add(step.saturating_mul(slot)),
        position.y.saturating_add(step.saturating_mul(slot)),
    ));
}

/// Present a fully rendered helper window according to the daemon-owned focus decision.
/// Foreground uses the regular Tauri activation path; background cascade must not activate NSApp.
pub(crate) fn finalize_popup_show(
    app: &tauri::AppHandle,
    presentation: crate::ipc::PopupPresentation,
) {
    use tauri::Manager;
    if let Some(bridge) = app.try_state::<GuiBridge>() {
        if !bridge.begin_presentation() {
            return;
        }
    }
    if let Some(warm) = app.try_state::<WarmPopup>() {
        if warm.finalized.swap(true, Ordering::SeqCst) {
            return;
        }
    }
    let Some(win) = app.get_webview_window("popup") else {
        return;
    };
    // Recover invalid shared preferences before restoring either a cold or warm popup.
    let config = AppConfig::load_without_secrets();
    let (width, height) = popup_size::restored_size_live(&config.channels.popup);
    let restore = popup_size::platform_window_size(
        (width, height),
        page_scale_for(app),
        cfg!(target_os = "linux"),
    )
    .unwrap_or((width, height));
    app.state::<std::sync::Mutex<popup_size::SizeMemory>>()
        .lock()
        .unwrap()
        .restoring((width, height));
    let _ = win.set_size(tauri::LogicalSize::new(restore.0, restore.1));
    let _ = win.set_always_on_top(config.general.always_on_top);
    // Apply the latest native appearance in case the theme changed while prewarmed.
    crate::commands::apply_theme_to_windows(app, &crate::commands::theme_str(config.general.theme));
    #[cfg(target_os = "macos")]
    {
        // Promote the prewarmed helper from Accessory to Regular and restore the embedded Dock icon.
        crate::macos_dock_icon::set_activation_policy(app, tauri::ActivationPolicy::Regular);
        if let Ok(ns) = win.ns_window() {
            crate::macos_window_anim::set_appear_animation(
                ns,
                config.general.appear_animation.ns_animation_behavior(),
            );
        }
        // Reapply the native material only when effect or resolved background changed since prewarm.
        let window_bg = background_for(resolved_theme(&config));
        set_runtime_window_effect_with_bg(&win, config.general.window_effect, window_bg);
        let count = app
            .try_state::<WarmPopup>()
            .and_then(|w| {
                w.show.lock().ok().and_then(|g| {
                    g.as_ref()
                        .and_then(|s| s.interaction.ask())
                        .map(|request| request.questions.len())
                })
            })
            .or_else(|| {
                app.try_state::<AppState>().and_then(|state| {
                    state
                        .interaction
                        .ask()
                        .map(|request| request.questions.len())
                })
            })
            .unwrap_or(0);
        crate::macos_dock_icon::announce_questions(count);
    }
    match presentation {
        crate::ipc::PopupPresentation::Foreground => {
            let _ = win.show();
            let _ = win.set_focus();
        }
        crate::ipc::PopupPresentation::BackgroundCascade {
            cascade_index,
            behind_window_number,
        } => {
            #[cfg(target_os = "macos")]
            if let Ok(ns_window) = win.ns_window() {
                crate::macos_window_order::cascade(ns_window, cascade_index);
                crate::macos_window_order::show_behind(ns_window, behind_window_number);
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = behind_window_number;
                cascade_popup_position(&win, cascade_index);
                let _ = win.show();
            }
        }
    }
    crate::perf::mark_env("gui.win_show");
    crate::sound::play(&config.general.popup_sound);
}

/// Exit code used when no configured channel can handle a request.
pub const EXIT_NO_CHANNEL: i32 = 3;

/// Returns whether the Telegram channel has complete, valid connection settings.
pub(crate) fn is_telegram_active(config: &AppConfig) -> bool {
    let telegram = &config.channels.telegram;
    telegram.enabled
        && TelegramClient::new(
            telegram.bot_token.clone(),
            telegram.chat_id.clone(),
            telegram.api_base_url.clone(),
        )
        .is_ok()
}

/// Returns whether the DingTalk channel has complete, valid connection settings.
pub(crate) fn is_dingding_active(config: &AppConfig) -> bool {
    let dingding = &config.channels.dingding;
    dingding.enabled && DingTalkClient::new(dingding).is_ok()
}

/// Returns whether the Feishu channel has complete, valid connection settings.
pub(crate) fn is_feishu_active(config: &AppConfig) -> bool {
    let feishu = &config.channels.feishu;
    feishu.enabled && !feishu.open_id.trim().is_empty() && FeishuClient::new(feishu).is_ok()
}

/// Returns whether the Slack channel has complete, valid connection settings.
pub(crate) fn is_slack_active(config: &AppConfig) -> bool {
    let slack = &config.channels.slack;
    slack.enabled && !slack.user_id.trim().is_empty() && SlackClient::new(slack).is_ok()
}

/// Whether the iOS channel has the settings a broker connection needs. Whether a phone can be
/// reached right now is runtime state of the daemon's gateway, checked separately.
pub(crate) fn is_ios_active(config: &AppConfig) -> bool {
    let ios = &config.channels.ios;
    if ios.mode.is_direct() {
        return ios.enabled;
    }
    ios.enabled
        && !ios.host.trim().is_empty()
        && !ios.password.trim().is_empty()
        && crate::ios::wire::is_valid_broker_user(ios.username.trim())
}

/// 设置模式：创建设置窗口。
pub fn run_settings(config: AppConfig) -> ! {
    let lang = Lang::resolve(&config.general.language);
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: crate::models::source_name(),
        project: crate::project::detect(),
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    if let Err(e) = launch(state, View::Settings, None) {
        stderr_redirect::eprintln_real(&format!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "app.settingsLaunchFailed").replace("{e}", &e.to_string())
        ));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// 历史模式：创建独立历史窗口（独立 GUI 进程，不经 Daemon；与 `--settings` 同机制）。
/// `all` 为 true 时默认展示全部项目，否则默认 `project`（向上找 .git 根、回退 cwd）。
pub fn run_history(project: String, all: bool, config: AppConfig) -> ! {
    let lang = Lang::resolve(&config.general.language);
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: crate::models::source_name(),
        project,
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    if let Err(e) = launch(state, View::History { all }, None) {
        stderr_redirect::eprintln_real(&format!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "app.historyLaunchFailed").replace("{e}", &e.to_string())
        ));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// 待办窗口模式：独立进程建窗（gui-host 不可用时的兜底；与 `--settings` / `--history` 同机制）。
/// `project` 为预选项目 key（通常是 CLI cwd 的 git 根），写入 `AppState.project`。
pub fn run_todos(project: String, config: AppConfig) -> ! {
    let lang = Lang::resolve(&config.general.language);
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: crate::models::source_name(),
        project,
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    if let Err(e) = launch(state, View::Todos, None) {
        stderr_redirect::eprintln_real(&format!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "app.todosLaunchFailed").replace("{e}", &e.to_string())
        ));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// Open the `AskHuman agents monitor` window and subscribe to daemon snapshots.
pub fn run_agents(config: AppConfig) -> ! {
    let lang = Lang::resolve(&config.general.language);
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: crate::models::source_name(),
        project: crate::project::detect(),
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    if let Err(e) = launch(state, View::Agents, None) {
        stderr_redirect::eprintln_real(&format!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "app.agentsLaunchFailed").replace("{e}", &e.to_string())
        ));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// 统一 GUI 宿主入口（`AskHuman --gui-host`，spec D2）：单实例托盘 + 设置/历史/Agent 窗口宿主。
///
/// 抢宿主单实例锁失败（已有宿主）即直接退出；成功则进入 Tauri 事件循环常驻，
/// 经自有 IPC 接收开窗请求、订阅 daemon 状态驱动托盘、监听配置热更新。
pub fn run_gui_host(config: AppConfig) -> ! {
    if !gui_host::acquire_singleton() {
        // 已有宿主在跑（或锁被占）：本进程多余，直接退出。
        std::process::exit(0);
    }
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: crate::models::source_name(),
        project: crate::project::detect(),
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    if let Err(e) = launch(state, View::GuiHost, None) {
        stderr_redirect::eprintln_real(&format!("askhuman gui-host failed: {}", e));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// GUI Helper 模式入口（`AskHuman --popup --endpoint <sock> --token <tok>`，由 Daemon 拉起）。
///
/// 流程：连 Daemon → 出示一次性 token → 收 `show` → 本进程主线程跑 Tauri 弹窗；
/// 用户作答 / 取消经 IPC `answer` 回 Daemon；收到 `cancel` 或连接断开即退出。
pub fn run_popup_host(token: String, handoff_id: Option<String>) -> ! {
    use crate::ipc::{self, ServerMsg};
    use tokio::io::BufReader;
    let reload_handoff = handoff_id
        .as_deref()
        .and_then(popup_reload::load_and_consume);
    let config = AppConfig::load_without_secrets();
    let persistent = config.general.new_window_design;
    let reconnect_token = token.clone();
    let connected = tauri::async_runtime::block_on(async move {
        let stream = crate::client::connect_stream().await?;
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        let (hello, supported) = popup_recovery::host_hello(&token, Vec::new(), persistent).await;
        ipc::write_msg(&mut writer, &hello).await?;
        match ipc::read_msg::<_, ServerMsg>(&mut reader).await? {
            Some(ServerMsg::PopupHostAccepted {
                generation,
                recovered,
                protocol_version: ipc::PROTOCOL_VERSION,
                accepts_popup_rows,
            }) => Ok((
                reader,
                writer,
                generation,
                recovered,
                supported,
                accepts_popup_rows,
            )),
            _ => Err(std::io::Error::other(
                "popup host was not accepted by daemon",
            )),
        }
    });
    let (reader, writer, generation, recovered, supported, accepts_popup_rows) = match connected {
        Ok(connection) => connection,
        Err(error) => {
            stderr_redirect::eprintln_real(&format!("popup host connection failed: {error}"));
            std::process::exit(3);
        }
    };
    let (tx, reader) = popup_recovery::bridge(
        reader,
        writer,
        popup_recovery::Kind::Host {
            token: reconnect_token,
            persistent,
            accepts_popup_rows,
        },
        supported,
    );
    let state = AppState {
        caller_cwd: None,
        interaction: InteractionRequest::Ask(AskRequest::new(
            crate::models::MessagePrompt::default(),
            Vec::new(),
            false,
        )),
        popup_edit: None,
        config,
        source: String::new(),
        project: String::new(),
        agent_kind: None,
        agent_session_id: None,
        agent_session_title: Default::default(),
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        created_at_ms: 0,
    };
    let ipc = PopupIpc {
        recoverable: supported,
        host: Some((generation, recovered)),
        reload_handoff,
        gui_tx: tx,
        request_id: String::new(),
        reader,
        warm: true,
    };
    if let Err(error) = launch(state, View::PopupInbox, Some(ipc)) {
        stderr_redirect::eprintln_real(&format!("popup host startup failed: {error}"));
        std::process::exit(3);
    }
    std::process::exit(0);
}

pub fn run_gui_helper(_endpoint: String, token: String, warm: bool) -> ! {
    use crate::ipc::{self, ClientMsg, ServerMsg};
    use tokio::io::BufReader;

    crate::perf::mark_env("gui.start");

    // 方案6 预热模式：连接 + 发 `GuiWarmReady`，立即建窗挂载、隐藏待命；首条 `Show` 在 reader 循环里领用。
    if warm {
        let connected = tauri::async_runtime::block_on(async move {
            let stream = crate::client::connect_stream().await?;
            let (r, mut w) = stream.into_split();
            let supported = crate::client::recovery::available().await;
            let hello = if supported {
                popup_recovery::operation(crate::daemon::recovery::ClientOperation::WarmPopup {
                    pid: std::process::id(),
                })
            } else {
                ClientMsg::GuiWarmReady
            };
            ipc::write_msg(&mut w, &hello).await?;
            Ok::<_, std::io::Error>((BufReader::new(r), w, supported))
        });
        let (reader, writer, supported) = match connected {
            Ok(v) => v,
            Err(e) => {
                stderr_redirect::eprintln_real(&format!("askhuman warm popup helper: {}", e));
                std::process::exit(3);
            }
        };
        let (gui_tx, reader) = popup_recovery::bridge(
            reader,
            writer,
            popup_recovery::Kind::Independent {
                token: None,
                request_id: None,
            },
            supported,
        );
        // 待命态：无请求；source/project/agent 等领用时由 `Show` 注入（见 setup 的 reader 循环）。
        let state = AppState {
            caller_cwd: None,
            interaction: InteractionRequest::Ask(AskRequest::new(
                crate::models::MessagePrompt::default(),
                Vec::new(),
                false,
            )),
            popup_edit: None,
            config: AppConfig::load_without_secrets(),
            source: String::new(),
            project: String::new(),
            agent_kind: None,
            agent_session_id: None,
            agent_session_title: Default::default(),
            mcp_instance_id: None,
            agent_pid: None,
            agent_console_session_id: None,
            // 待命态：领用时由 `Show` 注入真正的创建时刻（popup_init 读 WarmPopup.show）。
            created_at_ms: 0,
        };
        let popup_ipc = PopupIpc {
            recoverable: supported,
            host: None,
            reload_handoff: None,
            gui_tx,
            request_id: String::new(),
            reader,
            warm: true,
        };
        if let Err(e) = launch(state, View::Popup, Some(popup_ipc)) {
            stderr_redirect::eprintln_real(&format!("askhuman warm popup helper failed: {}", e));
            std::process::exit(3);
        }
        std::process::exit(0);
    }

    // 连接 + 握手 + 读 show（在 Tauri 全局运行时上完成，确保后续读写任务同一 reactor）。
    let reconnect_token = token.clone();
    let connected = tauri::async_runtime::block_on(async move {
        let stream = crate::client::connect_stream().await?;
        let (r, mut w) = stream.into_split();
        let mut reader = BufReader::new(r);
        let (hello, supported) = popup_recovery::independent_hello(&token).await;
        ipc::write_msg(&mut w, &hello).await?;
        loop {
            match ipc::read_msg::<_, ServerMsg>(&mut reader).await? {
                Some(ServerMsg::Show(show)) => {
                    return Ok::<_, std::io::Error>((show, reader, w, supported))
                }
                Some(_) => continue,
                None => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "daemon closed before show",
                    ))
                }
            }
        }
    });

    let (show, reader, writer, supported) = match connected {
        Ok(v) => v,
        Err(e) => {
            stderr_redirect::eprintln_real(&format!("askhuman popup helper: {}", e));
            std::process::exit(3);
        }
    };
    crate::perf::mark_env("gui.show_recv");

    let (gui_tx, reader) = popup_recovery::bridge(
        reader,
        writer,
        popup_recovery::Kind::Independent {
            token: Some(reconnect_token),
            request_id: Some(show.request_id.clone()),
        },
        supported,
    );

    let request_id = show.request_id.clone();
    let state = AppState {
        caller_cwd: show.caller_cwd,
        interaction: show.interaction,
        popup_edit: show.popup_edit,
        // The popup helper never connects to IM (the daemon does); it only needs general/theme/
        // popup-size config. Skip keychain via load_without_secrets().
        config: AppConfig::load_without_secrets(),
        source: show.source,
        project: show.project,
        agent_kind: show.agent_kind,
        agent_session_id: show.agent_session_id,
        agent_session_title: std::sync::Mutex::new(show.agent_session_title),
        mcp_instance_id: show.mcp_instance_id,
        agent_pid: show.agent_pid,
        agent_console_session_id: show.agent_console_session_id,
        created_at_ms: show.created_at_ms,
    };
    let popup_ipc = PopupIpc {
        recoverable: supported,
        host: None,
        reload_handoff: None,
        gui_tx,
        request_id,
        reader,
        warm: false,
    };
    if let Err(e) = launch(state, View::Popup, Some(popup_ipc)) {
        stderr_redirect::eprintln_real(&format!("askhuman popup helper failed: {}", e));
        std::process::exit(3);
    }
    std::process::exit(0);
}

/// 统一启动入口：`generate_context!` 每个二进制只能展开一次，故所有窗口共用此路径。
/// 成功路径在内部进入事件循环并退出进程（不返回）；构建失败返回 `Err` 供调用方兜底。
fn launch(state: AppState, view: View, popup_ipc: Option<PopupIpc>) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    if matches!(view, View::Popup | View::PopupInbox) {
        unsafe extern "C" {
            fn ah_preserve_popup_quotes();
        }
        // SAFETY: The linked Swift function takes no arguments. Run before WebKit initializes.
        unsafe { ah_preserve_popup_quotes() };
    }

    let theme = window_theme(&state.config);
    let popup_theme = state.config.general.theme;
    let raise_on_ask = state.config.experimental.inbox_raise_on_ask;
    let lang = Lang::resolve(&state.config.general.language);
    let menu_persistent = state.config.general.new_window_design;
    let window_bg = background_for(resolved_theme(&state.config));
    let popup_host = matches!(view, View::PopupInbox);
    let persistent = popup_host && menu_persistent;
    let inbox_pinned = popup_host && popup_size::read_inbox_always_on_top();
    let pin_state = persistent.then_some(inbox_pinned);
    let (popup_w, popup_h) = if persistent {
        popup_size::workspace_size(&state.config.channels.popup)
    } else {
        popup_size::restored_size_live(&state.config.channels.popup)
    };
    #[cfg(target_os = "macos")]
    // Both background hosts can launch before the first delivery is known. Only explicit
    // user actions should activate them, independently of the popup's window level.
    if matches!(view, View::PopupInbox | View::GuiHost) {
        tao::platform::macos::set_activate_on_launch(false);
    }
    let pin_preference = state.config.general.always_on_top;
    let always_on_top = pin_state.unwrap_or(pin_preference);
    let window_effect = state.config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    // 方案6 预热弹窗：建窗后隐藏待命、不带请求，由首条 `Show` 领用上屏（延后 show）。
    let warm = popup_ipc.as_ref().map(|i| i.warm).unwrap_or(false);
    // 提问模式下抑制「关窗即退出」：收尾 / 等待 Daemon 收尾时弹窗会先关，需留进程主动退出。
    // 设置模式不抑制，关窗即正常退出。宿主模式恒抑制（窗口全关后是否退出由宿主自身判定）。
    let prevent_autoexit = matches!(view, View::Popup | View::PopupInbox | View::GuiHost);

    crate::perf::mark_env("gui.build_start");
    let builder = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol(
            crate::local_image::SCHEME,
            crate::local_image::serve,
        )
        .register_asynchronous_uri_scheme_protocol(
            crate::html_sandbox::SCHEME,
            crate::html_sandbox::serve,
        )
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_liquid_glass::init())
        .manage(state)
        .manage(Mutex::new(FileWatchRegistry::default()))
        .manage(std::sync::Mutex::new(popup_size::SizeMemory::default()))
        .manage(std::sync::Mutex::<popup_size::AuxSizeMemories>::default())
        .manage(std::sync::Mutex::new(popup_preview::Controller::default()))
        .manage(popup_preview::HistoryController::default())
        .manage(crate::attachment_preview::ReadGeneration::default())
        .manage(crate::attachment_preview::NativeGeneration::default())
        .manage(crate::attachment_preview::NativePermits::default())
        .manage(linked_files::LinkedFiles::default())
        .manage(crate::local_image::Registry::default())
        .manage(crate::html_sandbox::Registry::default());
    #[cfg(target_os = "linux")]
    let builder = builder.manage(linux_dpi::PageScaleState::default());
    let builder = app_menu::attach(builder, lang, menu_persistent, pin_state);
    let app = builder
        .invoke_handler(invoke::handle)
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Destroyed) {
                #[cfg(target_os = "macos")]
                {
                    forget_applied_window_effect(window.label());
                    macos_titlebar_drag::forget_window(window.label());
                }
                window
                    .state::<Mutex<FileWatchRegistry>>()
                    .lock()
                    .unwrap()
                    .unregister(window.label());
                window
                    .app_handle()
                    .state::<crate::local_image::Registry>()
                    .release_window(window.label());
                window
                    .app_handle()
                    .state::<crate::html_sandbox::Registry>()
                    .release_window(window.label());
            }
            match (window.label(), AuxWindow::from_label(window.label())) {
                // 弹窗：关闭即取消 / 记忆尺寸。
                ("popup", _) => match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        inbox_window::dismiss_peeks(window.app_handle());
                        popup_size::flush_pending_geometry();
                        use tauri::Emitter;
                        let app = window.app_handle();
                        if app.try_state::<popup_inbox::Inbox>().is_some() {
                            api.prevent_close();
                            let _ = app.emit("popup-inbox-close", ());
                            return;
                        }
                        // 已在收尾（提交/取消触发的 w.close()）→ 放行关闭。
                        let finishing = app
                            .try_state::<GuiBridge>()
                            .map(|b| b.is_done())
                            .unwrap_or(false);
                        if !finishing {
                            // 原生关闭按钮：与 ⌘W 一致——阻止本次关闭，交前端决定（有输入则二次确认）。
                            api.prevent_close();
                            let _ = app.emit("popup-close-requested", ());
                        }
                    }
                    WindowEvent::Resized(size) => {
                        inbox_window::dismiss_peeks(window.app_handle());
                        persist_popup_size(window, *size);
                    }
                    WindowEvent::Moved(_) => {
                        inbox_window::dismiss_peeks(window.app_handle());
                        popup_preview::moved(window);
                        if let Err(e) = inbox_window::main_moved(window) {
                            stderr_redirect::eprintln_real(&format!("Failed to read inbox position: {e}"));
                        }
                    }
                    WindowEvent::ScaleFactorChanged { new_inner_size, .. } => {
                        inbox_window::dismiss_peeks(window.app_handle());
                        persist_popup_size(window, *new_inner_size);
                        popup_preview::moved(window);
                    }
                    WindowEvent::Focused(focused) => {
                        // Elsewhere than macOS the window's focus is the "user is in AskHuman" signal (macOS reports the
                        // application's activation instead, which focus moving between this process's windows does not touch).
                        if !cfg!(target_os = "macos") {
                            popup_activation::window_focus(window.app_handle(), *focused);
                        }
                        if *focused {
                            popup_preview::moved(window);
                            if let Some(bridge) = window.app_handle().try_state::<GuiBridge>() {
                                bridge.send_popup_focused();
                            }
                        }
                    }
                    WindowEvent::Destroyed => {
                        inbox_window::dismiss_peeks(window.app_handle());
                        popup_size::flush_pending_geometry();
                        inbox_window::flush_main_position();
                        if window
                            .app_handle()
                            .try_state::<popup_inbox::Inbox>()
                            .is_some()
                        {
                            window.app_handle().exit(3);
                            return;
                        }
                        if let Some(bridge) = window.app_handle().try_state::<GuiBridge>() {
                            bridge.popup_destroyed();
                        }
                    }
                    _ => {}
                },
                // History projects attachment resizes into separate main and preview widths.
                (_, Some(AuxWindow::History)) => match event {
                    WindowEvent::CloseRequested { .. } => {
                        popup_size::flush_pending_geometry();
                        #[cfg(target_os = "macos")]
                        {
                            crate::macos_attachment_preview::release_window(window);
                            clear_window_glass(window);
                        }
                    }
                    WindowEvent::Resized(size) => {
                        persist_history_size(window, *size);
                    }
                    WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                        popup_preview::moved(window)
                    }
                    WindowEvent::Focused(true) => popup_preview::moved(window),
                    WindowEvent::Destroyed => {
                        popup_size::flush_pending_geometry();
                        forget_aux_size(window.app_handle(), AuxWindow::History);
                        attachment_owner::forget_history(window.app_handle());
                    }
                    _ => {}
                },
                (_, Some(kind)) => match event {
                    WindowEvent::CloseRequested { .. } => {
                        popup_size::flush_pending_geometry();
                        #[cfg(target_os = "macos")]
                        clear_window_glass(window);
                    }
                    WindowEvent::Resized(size) => {
                        persist_aux_window_size(window, kind, *size);
                    }
                    WindowEvent::Destroyed => {
                        popup_size::flush_pending_geometry();
                        forget_aux_size(window.app_handle(), kind);
                    }
                    _ => {}
                },
                (inbox_window::LABEL, _) => {
                    if let WindowEvent::Moved(position) = event {
                        inbox_flight::moved(window.app_handle(), *position);
                    }
                }
                // The away-mode capsule: remember where the user drags it.
                (away_capsule::LABEL, _) => {
                    if matches!(event, WindowEvent::Moved(_)) {
                        away_capsule::moved(window);
                    }
                }
                // Release the remaining hosted windows' cached glass views before label reuse.
                #[cfg(target_os = "macos")]
                (l, _) if gui_host::is_hosted_label(l) => {
                    if matches!(event, WindowEvent::CloseRequested { .. }) {
                        clear_window_glass(window);
                    }
                }
                _ => {}
            }
            if matches!(event, WindowEvent::Destroyed) && gui_host::is_hosted_label(window.label())
            {
                // 宿主模式：托管窗口销毁后重算窗口计数（驱动 daemon 续命与宿主退出判定）。
                let app = window.app_handle();
                if app.try_state::<gui_host::HostState>().is_some() {
                    gui_host::recount_windows(app);
                }
            }
        })
        .on_menu_event(|app, event| {
            // The application menu exists in every GUI process; its entries are its own.
            if app_menu::handle_event(app, event.id().as_ref()) {
                return;
            }
            popup_preview_actions::handle_menu(app, event.id().as_ref());
            // 托盘菜单事件仅在宿主进程内有 HostState；其余进程无托盘、忽略。
            if app.try_state::<gui_host::HostState>().is_some() {
                gui_host::on_menu_event(app, event.id().as_ref());
            }
        })
        .setup(move |app| {
            session_exit::observe(app.handle());
            #[cfg(not(target_os = "macos"))]
            app.manage(popup_preview_actions::MenuOwner::default());
            // Configure initial macOS activation policy before `applicationDidFinishLaunching:`.
            // GUI host sets its own policy inside `gui_host::setup` based on `menuBarIcon` and `newWindowDesign`.
            #[cfg(target_os = "macos")]
            if !matches!(view, View::GuiHost) {
                let initial_policy = if warm && !persistent {
                    tauri::ActivationPolicy::Accessory
                } else {
                    tauri::ActivationPolicy::Regular
                };
                crate::macos_dock_icon::configure_initial_policy(app, initial_policy);
            }
            match view {
                View::Popup | View::PopupInbox => {
                    #[cfg(target_os = "linux")]
                    let initial_scale = linux_dpi::initialize_page_scale(app)?.get();
                    #[cfg(not(target_os = "linux"))]
                    let initial_scale = 1.0;
                    let initial_size = popup_size::platform_window_size(
                        (popup_w, popup_h),
                        initial_scale,
                        cfg!(target_os = "linux"),
                    )
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "popup initial size is invalid",
                        )
                    })?;
                    let minimum = popup_size::platform_window_size(
                        (popup_size::MIN_WIDTH, popup_size::MIN_HEIGHT),
                        initial_scale,
                        cfg!(target_os = "linux"),
                    )
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "popup minimum size is invalid",
                        )
                    })?;
                    {
                        let mut url = String::from(if matches!(view, View::PopupInbox) {
                            "index.html?view=popup-inbox"
                        } else {
                            "index.html?view=popup"
                        });
                        url.push_str("&lang=");
                        url.push_str(lang.code());
                        if matches!(view, View::PopupInbox) {
                            inbox_window::append_theme(&mut url, popup_theme);
                        }
                        if matches!(view, View::PopupInbox)
                            && crate::dev_instance::is_dev_instance()
                            && std::env::var("ASKHUMAN_INBOX_LAYOUT_REVIEW").as_deref() == Ok("1")
                        {
                            url.push_str("&layoutReview=1");
                        }
                        append_window_effect_query(&mut url, effective_window_effect);
                        let document_url = popup_navigation::document_url(app.config(), &url)?;
                        let reload_window = if matches!(view, View::PopupInbox) {
                            popup_ipc
                                .as_ref()
                                .and_then(|ipc| ipc.reload_handoff.as_ref())
                                // Only reuse the retiring frame when staying in the same window
                                // design; cross-mode reloads adopt the target design's own size.
                                .filter(|h| h.view.workspace.is_some() == persistent)
                                .and_then(|h| h.window.as_ref())
                                .filter(|g| g.is_valid())
                                .cloned()
                        } else {
                            None
                        };
                        let mut builder =
                            WebviewWindowBuilder::new(app, "popup", WebviewUrl::App(url.into()))
                                .initialization_script(include_str!("popup_navigation.js"))
                                .on_navigation(move |destination| {
                                    let allowed = popup_navigation::allows(&document_url, destination);
                                    if !allowed {
                                        crate::daemon::lifecycle::log_runtime_event(
                                            "popup_navigation",
                                            "blocked",
                                            None,
                                        );
                                    }
                                    allowed
                                })
                                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                                .title(crate::development::window_title(i18n::tr(lang, "title.popup")))
                                // 先隐藏构建，设好原生出现动画后再显示，触发 macOS 窗口出现动画。
                                .visible(false)
                                .focused(false)
                                .always_on_top(always_on_top)
                                // 方案6：禁用 WebView 后台节流，使隐藏/被遮挡时 rAF/定时器照常回调。预热窗长期隐藏；
                                // 且「内容绘制完成才 show()」依赖双 rAF，默认 Suspend 会暂停回调 → 永不上屏。
                                .background_throttling(
                                    tauri::utils::config::BackgroundThrottlingPolicy::Disabled,
                                )
                                .theme(theme);
                        if let Some(geom) = reload_window.as_ref() {
                            builder = builder
                                .inner_size(geom.width, geom.height)
                                .min_inner_size(
                                    minimum.0.min(geom.width),
                                    minimum.1.min(geom.height),
                                )
                                .position(geom.x, geom.y);
                            popup_inbox_geometry::seed_reload_geometry(app.handle(), geom);
                        } else {
                            builder = builder
                                .inner_size(initial_size.0, initial_size.1)
                                .min_inner_size(minimum.0, minimum.1);
                            if !persistent {
                                builder = builder.center();
                            }
                        }
                        if persistent {
                            builder = builder.min_inner_size(320., 260.).title("AskHuman");
                            #[cfg(target_os = "macos")]
                            { builder = builder.traffic_light_position(workspace_traffic_lights()); }
                        }
                        let win =
                            apply_surface(builder, window_bg, effective_window_effect).build()?;
                        if persistent && reload_window.is_none() {
                            inbox_window::restore_main_position(&win)?;
                        }
                        #[cfg(target_os = "macos")]
                        if let Ok(ns_window) = win.ns_window() {
                            // SAFETY: Tauri setup runs on the main thread and win owns the NSWindow.
                            unsafe { crate::macos_window_order::manage_in_spaces(ns_window) };
                        }
                        popup_drag_front::install(&win);
                        popup_scroll_phase::install(&win);
                        #[cfg(target_os = "macos")]
                        init_overlay_surface(&win, window_effect, window_bg);
                        // Todos may be added from the separate manager window, CLI, MCP, or IM
                        // while this question is open. Keep the popup's project list live.
                        watch_file(&win, WatchedFile::Todos);
                    }

                    if matches!(view, View::PopupInbox) {
                        popup_inbox::setup(app, popup_ipc.expect("popup inbox requires IPC"), persistent, raise_on_ask, pin_preference, inbox_pinned)?;
                    } else {
                        agent_refs_watch::start(app.handle().clone());
                        match popup_ipc {
                            // —— GUI Helper 模式：作答经 IPC 回 Daemon，无本地协调器 / 消息渠道 ——
                            Some(ipc) => {
                                let PopupIpc {
                                    recoverable,
                                    gui_tx,
                                    request_id,
                                    reader,
                                    warm: _,
                                    host: _,
                                    reload_handoff: _,
                                } = ipc;
                                app.manage(GuiBridge {
                                    recoverable,
                                    pending: Default::default(),
                                    tx: gui_tx,
                                    request_id: std::sync::Mutex::new(request_id),
                                    done: AtomicBool::new(false),
                                    ready_sent: AtomicBool::new(false),
                                    presented: AtomicBool::new(false),
                                    app: app.handle().clone(),
                                });
                                // 方案6 预热：manage 领用槽（None=待命）；首条 `Show` 经 reader 循环填入并唤醒前端。
                                if warm {
                                    app.manage(WarmPopup {
                                        show: std::sync::Mutex::new(None),
                                        finalized: AtomicBool::new(false),
                                    });
                                }
                                // 读 Daemon → GUI 的消息：被抢答 cancel / 连接断开 → 退出本进程。
                                let app_handle = app.handle().clone();
                                tauri::async_runtime::spawn(async move {
                                    let mut reader = reader;
                                    loop {
                                        match crate::ipc::read_msg::<_, crate::ipc::ServerMsg>(
                                            &mut reader,
                                        )
                                        .await
                                        {
                                            // 方案6 预热领用：首条 `Show` 把请求注入已挂载的待命弹窗。
                                            // 回填 GuiBridge.request_id + 存入领用槽，再 emit 唤醒前端拉取渲染
                                            //（前端 pull `popup_init` 取已领用请求 → 绘制 → 调 `popup_show_window` 上屏）。
                                            Ok(Some(crate::ipc::ServerMsg::Show(show))) => {
                                                use tauri::{Emitter, Manager};
                                                // 方案6 埋点：热 helper 无 perf env，领用时由 Show 注入 perf 上下文，
                                                // 使其 fe.painted/gui.win_show 与 CLI 同 perf_id 关联。
                                                crate::perf::set_runtime(
                                                    &show.perf_id,
                                                    show.perf_autodismiss,
                                                );
                                                crate::perf::mark_env("gui.show_recv");
                                                if let Some(bridge) =
                                                    app_handle.try_state::<GuiBridge>()
                                                {
                                                    bridge.set_request_id(show.request_id.clone());
                                                }
                                                if let Some(warm_state) =
                                                    app_handle.try_state::<WarmPopup>()
                                                {
                                                    *warm_state.show.lock().unwrap() = Some(show);
                                                }
                                                let _ = app_handle.emit("popup-show", ());
                                            }
                                            Ok(Some(crate::ipc::ServerMsg::PopupSessionTitle { request_id, title })) => {
                                                use tauri::Emitter;
                                                let matches = app_handle.try_state::<GuiBridge>()
                                                    .is_some_and(|bridge| bridge.request_id() == request_id && !bridge.done.load(Ordering::SeqCst));
                                                if !matches || title.trim().is_empty() { continue; }
                                                if let Some(warm) = app_handle.try_state::<WarmPopup>() {
                                                    if let Some(show) = warm.show.lock().unwrap().as_mut() {
                                                        if show.request_id == request_id { show.agent_session_title = Some(title.clone()); }
                                                    }
                                                } else if let Some(state) = app_handle.try_state::<AppState>() {
                                                    *state.agent_session_title.lock().unwrap() = Some(title.clone());
                                                }
                                                let _ = app_handle.emit("popup-session-title", serde_json::json!({ "requestId": request_id, "title": title }));
                                            }
                                            Ok(Some(crate::ipc::ServerMsg::PresentPopup {
                                                request_id,
                                                presentation,
                                            })) => {
                                                let matches = app_handle
                                                    .try_state::<GuiBridge>()
                                                    .map(|bridge| bridge.request_id() == request_id)
                                                    .unwrap_or(false);
                                                if !matches {
                                                    continue;
                                                }
                                                let app2 = app_handle.clone();
                                                let _ = app_handle.run_on_main_thread(move || {
                                                    finalize_popup_show(&app2, presentation);
                                                });
                                            }
                                            Ok(Some(crate::ipc::ServerMsg::PopupSubmissionAck { request_id, error, .. })) => {
                                                if let Some(bridge) = app_handle.try_state::<GuiBridge>() {
                                                    if bridge.request_id() == request_id { bridge.acknowledge(error); }
                                                }
                                            }
                                            Ok(Some(crate::ipc::ServerMsg::Recovery { version: crate::daemon::recovery::VERSION, event })) => {
                                                use tauri::Emitter;
                                                let updating = match serde_json::from_value::<crate::daemon::recovery::Event>(event) {
                                                    Ok(crate::daemon::recovery::Event::Updating) => true,
                                                    Ok(crate::daemon::recovery::Event::Updated) => false,
                                                    _ => continue,
                                                };
                                                let _ = app_handle.emit("popup-connection", updating);
                                            }
                                            Ok(Some(crate::ipc::ServerMsg::Cancel { .. })) => {
                                                let app2 = app_handle.clone();
                                                let _ = app_handle.run_on_main_thread(move || {
                                                    if let Some(bridge) =
                                                        app2.try_state::<GuiBridge>()
                                                    {
                                                        bridge.dismiss_from_daemon();
                                                    }
                                                });
                                            }
                                            // 配置实时变更（A12）：转发给前端实时切主题/语言。
                                            // 复用既有 "settings-updated" 事件（前端已监听 general 配置）。
                                            Ok(Some(crate::ipc::ServerMsg::ConfigChanged {
                                                general,
                                            })) => {
                                                use tauri::Emitter;
                                                // 先同步原生窗口外观：玻璃/毛玻璃材质随 NSAppearance 切换，
                                                // 仅靠前端 CSS 会出现「网页变浅、窗体仍深」（见 A12 实测）。
                                                if let Some(theme) =
                                                    general.get("theme").and_then(|t| t.as_str())
                                                {
                                                    crate::commands::apply_theme_to_windows(
                                                        &app_handle,
                                                        theme,
                                                    );
                                                }
                                                // Hot-sync the requested material to the in-flight helper.
                                                //（热待命进程不在 broadcast 列表，靠 finalize 领用时兜底）。
                                                // apply_window_effect_to_all 内部 hop 主线程（本 reader 在 tokio worker）。
                                                if let Some(effect) = general
                                                    .get("windowEffect")
                                                    .and_then(|v| v.as_str())
                                                    .and_then(parse_window_effect)
                                                {
                                                    apply_window_effect_to_all(&app_handle, effect);
                                                }
                                                if let Some(always_on_top) = general
                                                    .get("alwaysOnTop")
                                                    .and_then(serde_json::Value::as_bool)
                                                {
                                                    if let Some(window) =
                                                        app_handle.get_webview_window("popup")
                                                    {
                                                        let _ =
                                                            window.set_always_on_top(always_on_top);
                                                    }
                                                    if !always_on_top {
                                                        for (label, window) in
                                                            app_handle.webview_windows()
                                                        {
                                                            if gui_host::is_hosted_label(&label) {
                                                                let _ =
                                                                    window.set_always_on_top(false);
                                                            }
                                                        }
                                                    }
                                                }
                                                app_menu::refresh_from_general(
                                                    &app_handle,
                                                    &general,
                                                );
                                                let _ =
                                                    app_handle.emit("settings-updated", general);
                                            }
                                            // 版本自更新态（D→GUI）：缓存进程内 + emit 给弹窗前端
                                            // （弹窗挂载先 pull `popup_update_state` 取初值，再靠此事件实时更新）。
                                            Ok(Some(crate::ipc::ServerMsg::UpdateState {
                                                available,
                                                latest_version,
                                                pending,
                                            })) => {
                                                use tauri::Emitter;
                                                let payload = crate::commands::PushedUpdateState {
                                                    available,
                                                    latest_version,
                                                    pending,
                                                    apply_mode: crate::update::apply_mode(),
                                                };
                                                crate::commands::set_pushed_update(payload.clone());
                                                let _ = app_handle.emit("update-state", payload);
                                            }
                                            // 调用方 agent 异步解析结果（D→GUI，方案5/b）：缓存进程内 + emit
                                            // 给弹窗前端（弹窗挂载先 pull `popup_agent_resolved` 取初值，再靠
                                            // 此事件实时升级 badge / 「聚焦终端」）。
                                            Ok(Some(crate::ipc::ServerMsg::AgentResolved {
                                                request_id: _,
                                                kind,
                                                pid,
                                                launch_id,
                                                reply_mode,
                                            })) => {
                                                use tauri::Emitter;
                                                let payload = crate::commands::PushedAgent {
                                                    kind,
                                                    pid,
                                                    launch_id,
                                                    reply_mode,
                                                };
                                                crate::commands::set_pushed_agent(payload.clone());
                                                let _ = app_handle.emit("agent-resolved", payload);
                                            }
                                            // 托盘「待答」子菜单点击：聚焦本弹窗并通知前端闪烁边框。
                                            Ok(Some(crate::ipc::ServerMsg::FocusPopup {
                                                ..
                                            })) => {
                                                use tauri::Emitter;
                                                let app2 = app_handle.clone();
                                                let _ = app_handle.run_on_main_thread(move || {
                                                    if let Some(win) =
                                                        app2.get_webview_window("popup")
                                                    {
                                                        let _ = win.set_focus();
                                                    }
                                                    let _ = app2.emit("popup-flash", ());
                                                });
                                            }
                                            Ok(Some(_)) => {}
                                            Ok(None) | Err(_) => {
                                                app_handle.exit(0);
                                                break;
                                            }
                                        }
                                    }
                                });
                            }
                            None => unreachable!("popup view requires daemon IPC"),
                        }
                    }
                }
                View::Settings => {
                    #[cfg(target_os = "linux")]
                    linux_dpi::initialize_page_scale(app)?;
                    let config = AppConfig::load_without_secrets();
                    let _ = create_settings_window(app, &config, popup_pin(app, &config), None)?;
                }
                View::History { all } => {
                    let config = AppConfig::load_without_secrets();
                    #[cfg(target_os = "linux")]
                    linux_dpi::initialize_page_scale(app)?;
                    agent_refs_watch::start(app.handle().clone());
                    // 进程内默认项目（AppState.project = CLI 探测的当前项目）→ 传 None 沿用。
                    let _ = create_history_window(
                        app,
                        &config,
                        all,
                        None,
                        None,
                        false,
                        popup_pin(app, &config),
                    )?;
                }
                View::Todos => {
                    #[cfg(target_os = "linux")]
                    linux_dpi::initialize_page_scale(app)?;
                    let config = AppConfig::load_without_secrets();
                    // 预选项目在 AppState.project（CLI 探测的 cwd git 根）。
                    let project = app.state::<AppState>().project.clone();
                    let preselect = (!project.is_empty()).then_some(project.as_str());
                    let _ = create_todos_window(
                        app,
                        &config,
                        preselect,
                        None,
                        popup_pin(app, &config),
                    )?;
                }
                View::GuiHost => {
                    let handle = app.handle().clone();
                    #[cfg(target_os = "linux")]
                    linux_dpi::initialize_page_scale(app)?;
                    gui_host::setup(app, &handle.state::<AppState>().config)?;
                }
                View::Agents => {
                    #[cfg(target_os = "linux")]
                    linux_dpi::initialize_page_scale(app)?;
                    let config = AppConfig::load_without_secrets();
                    let _ = create_agents_window(
                        app,
                        &config,
                        AgentsOpenTarget::Session(None),
                        None,
                        popup_pin(app, &config),
                    )?;
                    // 订阅不在此处启动：daemon 一连上就推一帧立即快照，若现在就连，emit 会早于
                    // 前端注册 `agents-updated` 监听（Tauri 事件不缓存）而丢首帧，窗口空等到下一次
                    // 周期推送（15s 内随机）。改由前端挂载、监听就绪后经 `agents_start_subscription`
                    // 命令触发，保证首帧必被收到。
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    crate::perf::mark_env("gui.build_done");

    // The daemon drains PopupInbox stderr and retains it only on failure. Keep native fatal
    // errors visible there; other GUI roles still suppress routine platform noise.
    if !matches!(view, View::PopupInbox) {
        stderr_redirect::silence();
    }
    app.run(move |app_handle, event| {
        #[cfg(target_os = "macos")]
        if matches!(&event, RunEvent::Ready) {
            crate::macos_dock_icon::on_app_ready();
        }
        if matches!(&event, RunEvent::Exit) {
            popup_size::flush_pending_geometry();
            inbox_window::flush_main_position();
        }
        if matches!(&event, RunEvent::ExitRequested { .. } | RunEvent::Exit)
            && session_exit::is_ending()
        {
            return;
        }
        if let Some(inbox) = app_handle.try_state::<popup_inbox::Inbox>() {
            #[cfg(target_os = "macos")]
            if matches!(&event, RunEvent::Reopen { .. }) && inbox.persistent() {
                inbox.request_focus(app_handle, String::new());
            }
            if let RunEvent::ExitRequested { code, api, .. } = &event {
                if code.is_none() {
                    use tauri::Emitter;
                    api.prevent_exit();
                    // The persistent page also owns the open state of an empty window.
                    if !inbox.persistent() && inbox.snapshot().requests.is_empty() {
                        inbox.idle(app_handle);
                    } else {
                        let _ = app_handle.emit("popup-inbox-close", ());
                    }
                }
            }
            return;
        }
        // 宿主模式：托管窗口全关也不退出（是否退出由宿主自身 evaluate_exit 经 app.exit() 决定）。
        // 故拦下一切「关窗触发」的退出（code=None）；宿主主动退出走 app.exit(code) → code=Some 放行。
        if app_handle.try_state::<gui_host::HostState>().is_some() {
            if let RunEvent::ExitRequested { code, api, .. } = &event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
            return;
        }
        // Popup helpers keep the process alive until the daemon acknowledges cancellation and
        // closes the IPC stream. Standalone settings windows retain normal close-to-exit behavior.
        if prevent_autoexit {
            if let RunEvent::ExitRequested { code, api, .. } = &event {
                if code.is_none() {
                    if let Some(bridge) = app_handle.try_state::<GuiBridge>() {
                        // Native close or application quit asks the daemon to cancel. The reader
                        // exits after daemon-side channel finalizers have completed.
                        api.prevent_exit();
                        bridge.send_cancel();
                    }
                }
            }
        }
    });
    std::process::exit(0);
}

/// 渲染结果：把一个终态 `ChannelResult` 转成「给 stdout 的文本 / 给 stderr 的错误 + 退出码」。
///
/// Pure rendering function apart from attachment writes. The daemon returns its result to the
/// CLI over IPC.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderOutcome {
    /// 给 CLI stdout 的结果区块文本（不含尾换行；打印方负责换行）。
    pub stdout: String,
    /// 给 CLI stderr 的错误文本（仅错误路径有值；含 `Error:` 前缀）。
    pub stderr: Option<String>,
    /// 退出码：0（发送/取消正常）/ 1（落盘等错误）。
    pub exit_code: i32,
    /// True when the human approved the built-in "Approve & Hand Off" choice on a `whats_next`
    /// card. Daemon-internal handoff signal; omitted when false for wire compatibility.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whats_next_handoff_approved: bool,
}

/// 渲染终态结果（图片落盘到 `temp/askhuman/<request_id>/`）。文案按传入 `lang` 本地化。
///
/// 第二个返回值为**各题已落盘图片路径**（取消路径为空），供回复历史按路径记录复用；调用方
/// 通常只用第一个 `RenderOutcome`。
pub(crate) fn render_result(
    request: &AskRequest,
    result: &ChannelResult,
    project_dir: Option<&str>,
    lang: Lang,
) -> (
    RenderOutcome,
    Vec<Vec<String>>,
    Vec<crate::annotations::AttachmentAnnotationGroup>,
) {
    use crate::models::OutputFormat;
    // whats-next（spec todo-whats-next D3）：stdout 为一段纯文本（任务内容 / 固定结束句），
    // 取消沿用 `[status]`；附件仍落盘并以 `[files]` 附于文本后。
    if request.whats_next {
        return render_whats_next(request, result, project_dir, lang);
    }
    let json = request.output_format == OutputFormat::Json;
    match result.action {
        ChannelAction::Cancel => (
            RenderOutcome {
                stdout: if json {
                    output::render_json(request, result, &[], lang)
                } else {
                    output::cancel_output(lang)
                },
                stderr: None,
                exit_code: 0,
                whats_next_handoff_approved: false,
            },
            Vec::new(),
            Vec::new(),
        ),
        ChannelAction::Send => {
            // Save reply images per question so filenames never collide across questions.
            let mut image_paths_per_q: Vec<Vec<String>> = Vec::with_capacity(result.answers.len());
            for (i, answer) in result.answers.iter().enumerate() {
                let saved = if let Some(info) = request
                    .message
                    .development
                    .as_deref()
                    .filter(|info| crate::development::verification::retains_attachments(info))
                {
                    crate::development::verification::save_reply_images(
                        info,
                        &answer.images,
                        i,
                        lang,
                    )
                } else {
                    if request.recovery.is_some() {
                        image_writer::save_resumable(&answer.images, &request.id, i, lang)
                    } else {
                        image_writer::save(&answer.images, &request.id, i, lang)
                    }
                };
                match saved {
                    Ok(paths) => image_paths_per_q.push(paths),
                    Err(e) => {
                        return (
                            RenderOutcome {
                                stdout: String::new(),
                                stderr: Some(format!("{}{}", i18n::err_prefix(lang), e)),
                                exit_code: 1,
                                whats_next_handoff_approved: false,
                            },
                            Vec::new(),
                            Vec::new(),
                        );
                    }
                }
            }

            // Bake annotated image copies locally on the owning machine; annotated reply images
            // replace their unmarked copy in `[files]` while history retains the clean path.
            let base_dir = project_dir
                .filter(|s| !s.is_empty())
                .map(std::path::Path::new);
            let (materialized, reply_replacements) =
                crate::annotations::materialize_attachment_annotations(
                    request,
                    &result.attachment_annotations,
                    &image_paths_per_q,
                    base_dir,
                );
            let output_image_paths_per_q: Vec<Vec<String>> = image_paths_per_q
                .iter()
                .enumerate()
                .map(|(qi, paths)| {
                    paths
                        .iter()
                        .enumerate()
                        .map(|(ii, path)| {
                            reply_replacements
                                .get(&(qi, ii))
                                .cloned()
                                .unwrap_or_else(|| path.clone())
                        })
                        .collect()
                })
                .collect();

            let stdout = if json {
                output::render_json_with_attachments(
                    request,
                    result,
                    &output_image_paths_per_q,
                    &materialized,
                    lang,
                )
            } else {
                let rendered: Vec<output::RenderedAnswer> = result
                    .answers
                    .iter()
                    .enumerate()
                    .map(|(i, answer)| output::RenderedAnswer {
                        selected_options: &answer.selected_options,
                        user_input: answer.user_input.as_deref(),
                        image_paths: &output_image_paths_per_q[i],
                        file_paths: &answer.files,
                    })
                    .collect();
                output::aggregate_output_with_attachments(
                    lang,
                    &rendered,
                    &result.annotations,
                    &materialized,
                    &result.interjections,
                )
            };

            (
                RenderOutcome {
                    stdout,
                    stderr: None,
                    exit_code: 0,
                    whats_next_handoff_approved: false,
                },
                image_paths_per_q,
                materialized,
            )
        }
    }
}

/// whats-next 结果渲染（spec todo-whats-next D3）：提交映射（`output::whats_next_reply`）→
/// 一段纯文本；回答附带的图片照常落盘，与透传文件一起按 `[files]` 附于文本后。
fn render_whats_next(
    request: &AskRequest,
    result: &ChannelResult,
    project_dir: Option<&str>,
    lang: Lang,
) -> (
    RenderOutcome,
    Vec<Vec<String>>,
    Vec<crate::annotations::AttachmentAnnotationGroup>,
) {
    let reply = output::whats_next_reply(lang, request, result);
    // 落盘图片（仅 Send 路径有回答；取消路径 answers 为空，循环自然跳过）。
    let mut image_paths_per_q: Vec<Vec<String>> = Vec::with_capacity(result.answers.len());
    for (i, answer) in result.answers.iter().enumerate() {
        match if request.recovery.is_some() {
            image_writer::save_resumable(&answer.images, &request.id, i, lang)
        } else {
            image_writer::save(&answer.images, &request.id, i, lang)
        } {
            Ok(paths) => image_paths_per_q.push(paths),
            Err(e) => {
                return (
                    RenderOutcome {
                        stdout: String::new(),
                        stderr: Some(format!("{}{}", i18n::err_prefix(lang), e)),
                        exit_code: 1,
                        whats_next_handoff_approved: false,
                    },
                    Vec::new(),
                    Vec::new(),
                );
            }
        }
    }
    let base_dir = project_dir
        .filter(|s| !s.is_empty())
        .map(std::path::Path::new);
    let (materialized, reply_replacements) = if result.action == ChannelAction::Send {
        crate::annotations::materialize_attachment_annotations(
            request,
            &result.attachment_annotations,
            &image_paths_per_q,
            base_dir,
        )
    } else {
        (Vec::new(), std::collections::HashMap::new())
    };
    let replacements = &reply_replacements;
    let files: Vec<String> = image_paths_per_q
        .iter()
        .enumerate()
        .flat_map(|(qi, paths)| {
            paths.iter().enumerate().map(move |(ii, path)| {
                replacements
                    .get(&(qi, ii))
                    .cloned()
                    .unwrap_or_else(|| path.clone())
            })
        })
        .chain(result.answers.iter().flat_map(|a| a.files.iter().cloned()))
        .collect();
    let handoff_approved = matches!(reply, output::WhatsNextReply::HandOff(_));
    (
        RenderOutcome {
            stdout: output::whats_next_output_with_attachments(
                &reply,
                &files,
                &result.annotations,
                &materialized,
                &result.interjections,
                lang,
            ),
            stderr: None,
            exit_code: 0,
            whats_next_handoff_approved: handoff_approved,
        },
        image_paths_per_q,
        materialized,
    )
}

/// 解析“实际”主题：system 时探测系统深/浅色。
fn resolved_theme(config: &AppConfig) -> tauri::Theme {
    match config.general.theme {
        ThemeMode::Light => tauri::Theme::Light,
        ThemeMode::Dark => tauri::Theme::Dark,
        ThemeMode::System => match dark_light::detect() {
            Ok(dark_light::Mode::Dark) => tauri::Theme::Dark,
            _ => tauri::Theme::Light,
        },
    }
}

/// Resolve the persisted preference into a material supported by the current macOS runtime.
fn resolve_window_effect(requested: WindowEffect, glass_supported: bool) -> WindowEffect {
    match requested {
        WindowEffect::Glass if !glass_supported => WindowEffect::Blur,
        other => other,
    }
}

#[cfg(target_os = "macos")]
fn glass_supported() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

fn effective_window_effect(requested: WindowEffect) -> WindowEffect {
    #[cfg(target_os = "macos")]
    {
        resolve_window_effect(requested, glass_supported())
    }
    #[cfg(not(target_os = "macos"))]
    {
        requested
    }
}

/// Add the effective material to an internal window URL so first-frame CSS is correct.
fn append_window_effect_query(url: &mut String, effect: WindowEffect) {
    #[cfg(target_os = "macos")]
    {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("effect=");
        url.push_str(effect.as_str());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (url, effect);
}

/// Locks any WebView window to its initial route, blocks untrusted navigation (including
/// middle-click / auxclick link navigation), and denies new WebView windows.
pub(crate) fn lock_window_navigation<'a, R, M>(
    builder: WebviewWindowBuilder<'a, R, M>,
    config: &tauri::Config,
    route: &str,
) -> tauri::Result<WebviewWindowBuilder<'a, R, M>>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    let document_url = popup_navigation::document_url(config, route)?;
    Ok(builder
        .initialization_script(include_str!("popup_navigation.js"))
        .on_navigation(move |destination| popup_navigation::allows(&document_url, destination))
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny))
}

/// Platform-specific initial surface:
/// - macOS Blur gets Tauri's native `UnderWindowBackground` effect at build time;
/// - macOS Glass stays transparent until the plugin attaches `NSGlassEffectView` after build;
/// - macOS Solid starts with the current theme color and no Visual Effects view;
/// - other platforms keep their existing opaque background.
fn apply_surface<'a, R, M>(
    builder: WebviewWindowBuilder<'a, R, M>,
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] window_bg: tauri::window::Color,
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] effect: WindowEffect,
) -> WebviewWindowBuilder<'a, R, M>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    #[cfg(target_os = "macos")]
    {
        let builder = builder
            .transparent(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
        match effect {
            WindowEffect::Blur => builder.effects(
                EffectsBuilder::new()
                    .effect(Effect::UnderWindowBackground)
                    .state(EffectState::FollowsWindowActiveState)
                    .build(),
            ),
            WindowEffect::Glass => builder,
            WindowEffect::Solid => builder.background_color(window_bg),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder.background_color(window_bg)
    }
}

/// Where the traffic lights sit in a window whose sidebar runs up to the top edge (the persistent window and the Agent window):
/// centred on the heading row that both share (`--ws-heading` in `src/styles/workspace-shared.css`).
#[cfg(target_os = "macos")]
fn workspace_traffic_lights() -> tauri::LogicalPosition<f64> {
    tauri::LogicalPosition::new(17., 27.)
}

#[cfg(target_os = "macos")]
fn init_overlay_surface<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    effect: WindowEffect,
    window_bg: tauri::window::Color,
) {
    set_runtime_window_effect_with_bg(window, effect, window_bg);
    macos_titlebar_drag::install(window);
}

#[cfg(target_os = "macos")]
fn apply_liquid_glass<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Result<(), String> {
    use tauri_plugin_liquid_glass::{LiquidGlassConfig, LiquidGlassExt};
    window
        .liquid_glass()
        .set_effect(window, LiquidGlassConfig::default())
        .map_err(|error| error.to_string())
}

/// 窗口关闭前移除 Liquid Glass 背景：同时把插件按 label 缓存的注册表条目清掉，
/// 以便同 label 窗口下次重建时能重新走「create」分支挂上玻璃。须在视图仍存活时调用。
#[cfg(target_os = "macos")]
fn clear_window_glass(window: &tauri::Window) {
    use tauri_plugin_liquid_glass::{LiquidGlassConfig, LiquidGlassExt};
    forget_applied_window_effect(window.label());
    if let Some(w) = window.app_handle().get_webview_window(window.label()) {
        if let Err(error) = w.liquid_glass().set_effect(
            &w,
            LiquidGlassConfig {
                enabled: false,
                ..Default::default()
            },
        ) {
            stderr_redirect::eprintln_real(&format!(
                "window material cleanup failed: window={} error={error}",
                window.label()
            ));
        }
    }
}

#[cfg(target_os = "macos")]
fn disable_plugin_effect<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> Result<(), String> {
    use tauri_plugin_liquid_glass::{LiquidGlassConfig, LiquidGlassExt};
    window
        .liquid_glass()
        .set_effect(
            window,
            LiquidGlassConfig {
                enabled: false,
                ..Default::default()
            },
        )
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn remove_native_blur_views<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    if let Ok(ns) = window.ns_window() {
        crate::macos_window_anim::remove_vibrancy_views(ns);
    }
}

#[cfg(target_os = "macos")]
fn remove_all_native_effect_views<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    if let Ok(ns) = window.ns_window() {
        crate::macos_window_anim::remove_window_effect_views(ns);
    }
}

#[cfg(target_os = "macos")]
fn set_native_opaque<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, opaque: bool) {
    if let Ok(ns) = window.ns_window() {
        crate::macos_window_anim::set_window_opaque(ns, opaque);
    }
}

#[cfg(target_os = "macos")]
fn apply_native_glass<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Result<(), String> {
    set_native_opaque(window, false);
    window
        .set_background_color(Some(tauri::window::Color(0, 0, 0, 0)))
        .map_err(|error| error.to_string())?;
    remove_native_blur_views(window);
    apply_liquid_glass(window)
}

#[cfg(target_os = "macos")]
fn apply_native_blur<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Result<(), String> {
    disable_plugin_effect(window)?;
    set_native_opaque(window, false);
    window
        .set_background_color(Some(tauri::window::Color(0, 0, 0, 0)))
        .map_err(|error| error.to_string())?;
    remove_native_blur_views(window);
    window
        .set_effects(
            EffectsBuilder::new()
                .effect(Effect::UnderWindowBackground)
                .state(EffectState::FollowsWindowActiveState)
                .build(),
        )
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn apply_solid<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    window_bg: tauri::window::Color,
) -> Result<(), String> {
    let cleanup_result = disable_plugin_effect(window);
    remove_all_native_effect_views(window);
    let background_result = window
        .set_background_color(Some(window_bg))
        .map_err(|error| error.to_string());
    set_native_opaque(window, true);
    cleanup_result.and(background_result)
}

#[cfg(target_os = "macos")]
fn log_material_error<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    requested: WindowEffect,
    effective: WindowEffect,
    stage: &str,
    error: &str,
) {
    stderr_redirect::eprintln_real(&format!(
        "window material failed: window={} requested={} effective={} stage={} error={}",
        window.label(),
        requested.as_str(),
        effective.as_str(),
        stage,
        error
    ));
}

#[cfg(target_os = "macos")]
fn emit_window_effect<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, effect: WindowEffect) {
    use tauri::Emitter;
    if let Err(error) = window.emit("window-effect-changed", effect.as_str()) {
        stderr_redirect::eprintln_real(&format!(
            "window material event failed: window={} effect={} error={error}",
            window.label(),
            effect.as_str()
        ));
    }
}

#[cfg(target_os = "macos")]
type AppliedEffectMap =
    std::collections::HashMap<String, (usize, WindowEffect, [u8; 4], WindowEffect)>;

#[cfg(target_os = "macos")]
thread_local! {
    static APPLIED_WINDOW_EFFECT: std::cell::RefCell<AppliedEffectMap> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(target_os = "macos")]
fn forget_applied_window_effect(label: &str) {
    APPLIED_WINDOW_EFFECT.with(|map| {
        map.borrow_mut().remove(label);
    });
}

#[cfg(target_os = "macos")]
fn set_runtime_window_effect_with_bg<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    requested: WindowEffect,
    window_bg: tauri::window::Color,
) -> WindowEffect {
    let effective = effective_window_effect(requested);
    let bg_key = [window_bg.0, window_bg.1, window_bg.2, window_bg.3];
    let ns_key = window.ns_window().ok().map(|p| p as usize);
    let label = window.label();
    if let Some(ptr) = ns_key {
        let cached = APPLIED_WINDOW_EFFECT.with(|map| map.borrow().get(label).copied());
        if let Some((prev_ptr, prev_eff, prev_bg, prev_actual)) = cached {
            // Skip redundant AppKit vibrancy/glass teardown+rebuild when already applied to this
            // live NSWindow instance.
            if prev_ptr == ptr && prev_eff == effective && prev_bg == bg_key {
                emit_window_effect(window, prev_actual);
                return prev_actual;
            }
        }
    }
    let (actual, succeeded) = match effective {
        WindowEffect::Glass => match apply_native_glass(window) {
            Ok(()) => (WindowEffect::Glass, true),
            Err(error) => {
                log_material_error(window, requested, effective, "glass", &error);
                match apply_native_blur(window) {
                    Ok(()) => (WindowEffect::Blur, true),
                    Err(error) => {
                        log_material_error(window, requested, effective, "blur-fallback", &error);
                        let ok = match apply_solid(window, window_bg) {
                            Ok(()) => true,
                            Err(error) => {
                                log_material_error(
                                    window,
                                    requested,
                                    effective,
                                    "solid-fallback",
                                    &error,
                                );
                                false
                            }
                        };
                        (WindowEffect::Solid, ok)
                    }
                }
            }
        },
        WindowEffect::Blur => match apply_native_blur(window) {
            Ok(()) => (WindowEffect::Blur, true),
            Err(error) => {
                log_material_error(window, requested, effective, "blur", &error);
                let ok = match apply_solid(window, window_bg) {
                    Ok(()) => true,
                    Err(error) => {
                        log_material_error(window, requested, effective, "solid-fallback", &error);
                        false
                    }
                };
                (WindowEffect::Solid, ok)
            }
        },
        WindowEffect::Solid => {
            let ok = match apply_solid(window, window_bg) {
                Ok(()) => true,
                Err(error) => {
                    log_material_error(window, requested, effective, "solid", &error);
                    false
                }
            };
            (WindowEffect::Solid, ok)
        }
    };
    if let Some(ptr) = ns_key {
        APPLIED_WINDOW_EFFECT.with(|map| {
            let mut map = map.borrow_mut();
            if succeeded {
                map.insert(label.to_string(), (ptr, effective, bg_key, actual));
            } else {
                map.remove(label);
            }
        });
    }
    emit_window_effect(window, actual);
    actual
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_runtime_window_effect<R: tauri::Runtime>(
    _window: &tauri::WebviewWindow<R>,
    _requested: WindowEffect,
) {
}

/// Floating transparent windows that keep their own shaped backing instead of adopting
/// standard window materials or opaque solid backgrounds.
fn is_transparent_overlay_window(label: &str) -> bool {
    matches!(
        label,
        inbox_window::LABEL | inbox_flight::LABEL | away_capsule::LABEL
    ) || inbox_peek::is_label(label)
}

/// 对本进程内**全部** WebView 窗口套用窗口背景效果（设置页即时切换 + ConfigChanged 热同步）。
///
/// **必须 hop 到主线程**：AppKit 的 `removeFromSuperview` / `NSVisualEffectView` /
/// Liquid Glass 视图层级操作在非主线程会触发 AutoLayout 断言并 abort（实测 blur→glass 崩在
/// tokio-rt-worker）。调用方可在任意线程；本函数只把闭包投递到主 runloop，不阻塞等待。
pub(crate) fn apply_window_effect_to_all<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    effect: WindowEffect,
) {
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        use tauri::Manager;
        #[cfg(target_os = "macos")]
        let window_bg = {
            let config = AppConfig::load_without_secrets();
            background_for(resolved_theme(&config))
        };
        for (label, w) in app2.webview_windows() {
            if is_transparent_overlay_window(&label) {
                continue;
            }
            #[cfg(target_os = "macos")]
            set_runtime_window_effect_with_bg(&w, effect, window_bg);
            #[cfg(not(target_os = "macos"))]
            set_runtime_window_effect(&w, effect);
        }
    });
}

/// Refresh the native safety background after a theme change while Solid is active.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_solid_window_backgrounds<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window_bg: tauri::window::Color,
) {
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        use tauri::Manager;
        for (label, window) in app2.webview_windows() {
            if is_transparent_overlay_window(&label) {
                continue;
            }
            if let Err(error) = window.set_background_color(Some(window_bg)) {
                stderr_redirect::eprintln_real(&format!(
                    "solid window background refresh failed: window={} error={error}",
                    window.label()
                ));
            }
            set_native_opaque(&window, true);
        }
    });
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn refresh_solid_window_backgrounds<R: tauri::Runtime>(
    _app: &tauri::AppHandle<R>,
    _window_bg: tauri::window::Color,
) {
}

/// Parse the persisted `windowEffect` value from a general-config broadcast.
pub(crate) fn parse_window_effect(s: &str) -> Option<WindowEffect> {
    match s {
        "glass" => Some(WindowEffect::Glass),
        "blur" => Some(WindowEffect::Blur),
        "solid" => Some(WindowEffect::Solid),
        _ => None,
    }
}

#[cfg(test)]
mod window_effect_tests {
    use super::*;

    #[test]
    fn resolves_requested_material_against_glass_capability() {
        assert_eq!(
            resolve_window_effect(WindowEffect::Glass, true),
            WindowEffect::Glass
        );
        assert_eq!(
            resolve_window_effect(WindowEffect::Glass, false),
            WindowEffect::Blur
        );
        for supported in [false, true] {
            assert_eq!(
                resolve_window_effect(WindowEffect::Blur, supported),
                WindowEffect::Blur
            );
            assert_eq!(
                resolve_window_effect(WindowEffect::Solid, supported),
                WindowEffect::Solid
            );
        }
    }

    #[test]
    fn parses_all_persisted_material_values() {
        assert_eq!(parse_window_effect("glass"), Some(WindowEffect::Glass));
        assert_eq!(parse_window_effect("blur"), Some(WindowEffect::Blur));
        assert_eq!(parse_window_effect("solid"), Some(WindowEffect::Solid));
        assert_eq!(parse_window_effect("unknown"), None);
    }
}

/// Only a live popup can require an auxiliary window to float alongside it.
pub(crate) fn popup_pin<R, M>(manager: &M, config: &AppConfig) -> bool
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    if let Some(inbox) = manager.try_state::<popup_inbox::Inbox>() {
        return inbox.auxiliary_pin();
    }
    !config.general.new_window_design
        && config.general.always_on_top
        && manager.get_webview_window("popup").is_some()
}

/// Compute the window label for an interject composer window.
/// Shared between window creation and GUI Host focus/pin tracking so local and remote targets
/// always resolve to the exact same label.
pub(crate) fn interject_window_label(session: &str, target_host: Option<&str>) -> String {
    crate::gui_host::interject_label(
        &target_host.map_or_else(|| session.to_string(), |h| format!("{h}/{session}")),
    )
}

/// Synchronize `always_on_top`, restore if minimized, and focus an already-open auxiliary window.
///
/// Updating `always_on_top` before focusing ensures a window originally opened while idle
/// (`NSNormalWindowLevel` on macOS) can order in front of a floating popup (`NSFloatingWindowLevel`).
fn focus_existing_auxiliary_window<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    pin_above_popup: bool,
) {
    let _ = window.set_always_on_top(pin_above_popup);
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    let _ = window.set_focus();
}

/// 创建（或聚焦已存在的）设置窗口。供 `--settings` 启动与弹窗导航栏共用。
///
/// `pin_above_popup`：是否让窗口与置顶弹窗同级，确保新建获焦后浮于弹窗之上。由调用方判定——
/// 弹窗进程内建窗时为「本进程有 popup 且弹窗置顶」（见 [`popup_pin`]）；统一 GUI 宿主里
#[cfg(any(feature = "development-ui", test))]
fn development_window_url(lang: Lang, theme: crate::config::ThemeMode) -> String {
    let mut url = format!("secondary.html?view=development&lang={}", lang.code());
    inbox_window::append_theme(&mut url, theme);
    url
}

fn interject_window_url(
    lang: Lang,
    theme: crate::config::ThemeMode,
    target: &crate::gui_host::InterjectTarget,
    target_host: Option<&str>,
    effective_window_effect: WindowEffect,
) -> String {
    let mut url = format!(
        "secondary.html?view=interject&lang={}&session=",
        lang.code()
    );
    url.push_str(&urlencode(&target.session));
    if let Some(host) = target_host {
        url.push_str("&targetHost=");
        url.push_str(&urlencode(host));
    }
    if let Some(agent) = target.agent.as_deref() {
        url.push_str("&kind=");
        url.push_str(&urlencode(agent));
    }
    if let Some(cwd) = target.cwd.as_deref() {
        url.push_str("&project=");
        url.push_str(&urlencode(&crate::project::display_name(cwd)));
    }
    inbox_window::append_theme(&mut url, theme);
    append_window_effect_query(&mut url, effective_window_effect);
    url
}

/// 弹窗在**另一进程**，宿主据 daemon 在途请求数 + 置顶配置自行判定（见 `app::gui_host`）。
pub(crate) fn create_settings_window<R, M>(
    manager: &M,
    config: &AppConfig,
    pin_above_popup: bool,
    initial_tab: Option<&str>,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    if let Some(w) = manager.get_webview_window("settings") {
        focus_existing_auxiliary_window(&w, pin_above_popup);
        // 已开窗：经事件让前端切到目标 tab（前端 mount 时已注册监听）。
        if let Some(tab) = initial_tab {
            use tauri::Emitter;
            let _ = w.emit("settings-goto-tab", tab.to_string());
        }
        return Ok(false);
    }
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    // 新开窗：目标 tab 进初始 URL（无监听时序问题）。tab 值可带 `#elementId` 锚点后缀
    // （spec gui-agent-task-launch G5），必须转义避免 `#` 被当作 URL fragment 吞掉后续参数。
    let mut url = format!("secondary.html?view=settings&lang={}", lang.code());
    if let Some(tab) = initial_tab {
        url.push_str("&tab=");
        url.push_str(&urlencode(tab));
    }
    #[cfg(feature = "development-ui")]
    if std::env::var(crate::development::workbench::WINDOW_ENV)
        .is_ok_and(|kind| kind == "workbench")
    {
        url = development_window_url(lang, config.general.theme);
    }
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    append_window_effect_query(&mut url, effective_window_effect);
    let kind = AuxWindow::Settings;
    let (restored, initial, minimum) = aux_window_sizes(manager, config, kind)?;
    let builder =
        WebviewWindowBuilder::new(manager, "settings", WebviewUrl::App(url.clone().into()))
            .title(crate::development::window_title(i18n::tr(
                lang,
                "title.settings",
            )))
            // A sidebar and a page side by side: below 780 px the sidebar folds into a rail of icons
            // (see `shell.css`), which the minimum width still leaves a page to read in.
            .inner_size(initial.0, initial.1)
            .min_inner_size(minimum.0, minimum.1)
            .center()
            .always_on_top(pin_above_popup)
            .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let win = build_aux_window(
        manager,
        kind,
        restored,
        apply_surface(builder, window_bg, effective_window_effect),
    )?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    Ok(true)
}

/// Create (or focus) the setup wizard window (docs/specs/onboarding.md): a global singleton with
/// label `setup`. `page` is the wizard page to show (`agents` | `remote` | `done`): an open window
/// switches through the `setup-goto-page` event, a new one takes it in its URL.
/// `pin_above_popup` means the same as for [`create_settings_window`].
pub(crate) fn create_setup_window<R, M>(
    manager: &M,
    config: &AppConfig,
    page: Option<&str>,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    let page = page.filter(|page| !page.is_empty());
    if let Some(w) = manager.get_webview_window("setup") {
        focus_existing_auxiliary_window(&w, pin_above_popup);
        if let Some(page) = page {
            use tauri::Emitter;
            let _ = w.emit("setup-goto-page", page.to_string());
        }
        return Ok(false);
    }
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    let mut url = format!("secondary.html?view=setup&lang={}", lang.code());
    if let Some(page) = page {
        url.push_str("&page=");
        url.push_str(&urlencode(page));
    }
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    append_window_effect_query(&mut url, effective_window_effect);
    let builder = WebviewWindowBuilder::new(manager, "setup", WebviewUrl::App(url.clone().into()))
        .title(crate::development::window_title(i18n::tr(
            lang,
            "title.setup",
        )))
        .inner_size(640.0, 720.0)
        .min_inner_size(560.0, 600.0)
        .center()
        .always_on_top(pin_above_popup)
        .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let win = apply_surface(builder, window_bg, effective_window_effect).build()?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    Ok(true)
}

/// 创建（或聚焦已存在的）独立历史窗口。供 `--history` 启动与弹窗导航栏共用。
/// `all` 为 true 时窗口默认展示全部项目（经 URL 参数传递）。
/// `project_override` 为 Some 时（宿主路由场景）携带调用方项目 key，让窗口默认过滤到该项目，
/// 而非宿主进程自身的 `AppState.project`（宿主 cwd 通常无意义）；None 则沿用进程内默认。
/// `pin_above_popup`：是否浮于置顶弹窗之上（语义同 [`create_settings_window`]，由调用方判定）。
/// `keep`: neutral open. An already-open window is only brought forward without re-scoping;
/// a fresh window starts on all projects and all sessions (`all=1`).
pub(crate) fn create_history_window<R, M>(
    manager: &M,
    config: &AppConfig,
    all: bool,
    project_override: Option<&str>,
    history_target: Option<&crate::gui_host::HistoryOpenTarget>,
    keep: bool,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    if let Some(w) = manager.get_webview_window("history") {
        watch_file(&w, WatchedFile::History);
        use tauri::Emitter;
        if keep {
            focus_existing_auxiliary_window(&w, pin_above_popup);
            return Ok(false);
        }
        let _ = w.emit(
            "history-open-target",
            crate::gui_host::HistoryOpenRequest {
                all,
                project: project_override.map(str::to_string),
                target: history_target.cloned(),
            },
        );
        focus_existing_auxiliary_window(&w, pin_above_popup);
        return Ok(false);
    }
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    // 基础 URL；`all` 与 `project` 经 query 传给前端（前端 onMounted 据此设默认过滤）。
    let mut url = format!("secondary.html?view=history&lang={}", lang.code());
    if all || keep {
        url.push_str("&all=1");
    }
    if let Some(key) = project_override {
        // 携带项目 key + 预算好的展示名（避免前端再算 basename）；空串=未知项目（仍带参数以区分「未传」）。
        url.push_str("&project=");
        url.push_str(&urlencode(key));
        url.push_str("&projectName=");
        url.push_str(&urlencode(&crate::project::display_name(key)));
    }
    if let Some(target) = history_target {
        if let Ok(json) = serde_json::to_string(target) {
            url.push_str("&historyTarget=");
            url.push_str(&urlencode(&json));
        }
    }
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    append_window_effect_query(&mut url, effective_window_effect);
    let kind = AuxWindow::History;
    let (restored, initial, minimum) = aux_window_sizes(manager, config, kind)?;
    let builder =
        WebviewWindowBuilder::new(manager, "history", WebviewUrl::App(url.clone().into()))
            .title(crate::development::window_title(i18n::tr(
                lang,
                "title.history",
            )))
            .inner_size(initial.0, initial.1)
            .min_inner_size(minimum.0, minimum.1)
            .center()
            .always_on_top(pin_above_popup)
            .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let win = build_aux_window(
        manager,
        kind,
        restored,
        apply_surface(builder, window_bg, effective_window_effect),
    )?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    // 监听 history.jsonl 变更 → 通知历史窗口实时重载（写入方在别的进程，靠文件监听跨进程感知）。
    watch_file(&win, WatchedFile::History);
    Ok(true)
}

// Each process has one resolved instance, so each kind identifies one fixed set of paths.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum WatchedFile {
    History,
    Todos,
}

#[derive(Debug, PartialEq)]
enum WatchSignal {
    Changed,
    Titles,
    Stop,
}

type WatchSender = Arc<mpsc::Sender<WatchSignal>>;

#[derive(Default)]
struct FileWatchRegistry {
    subscriptions: HashMap<WatchedFile, HashSet<String>>,
    workers: HashMap<WatchedFile, WatchSender>,
}

impl FileWatchRegistry {
    fn subscribe(
        &mut self,
        file: WatchedFile,
        label: &str,
    ) -> Option<(WatchSender, mpsc::Receiver<WatchSignal>)> {
        self.subscriptions
            .entry(file)
            .or_default()
            .insert(label.to_owned());
        if self.workers.contains_key(&file) {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let tx = Arc::new(tx);
        self.workers.insert(file, tx.clone());
        Some((tx, rx))
    }

    fn failed(&mut self, file: WatchedFile, worker: &WatchSender) {
        // Keep the still-open labels. An older worker may fail after a close and reopen.
        if self
            .workers
            .get(&file)
            .is_some_and(|tx| Arc::ptr_eq(tx, worker))
        {
            self.workers.remove(&file);
        }
    }

    fn unregister(&mut self, label: &str) {
        self.subscriptions.retain(|file, labels| {
            labels.remove(label);
            if !labels.is_empty() {
                return true;
            }
            if let Some(tx) = self.workers.remove(file) {
                // A disconnected worker already stopped, including on a startup error.
                let _ = tx.send(WatchSignal::Stop);
            }
            false
        });
    }
}

fn watch_file<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, file: WatchedFile) {
    let app = window.app_handle();
    let registry = app.state::<Mutex<FileWatchRegistry>>();
    let Some((tx, rx)) = registry.lock().unwrap().subscribe(file, window.label()) else {
        return;
    };
    let app = app.clone();
    let worker = tx.clone();
    if let Err(error) = std::thread::Builder::new().spawn(move || {
        use tauri::Emitter;
        if let Err(error) = run_file_watch(file, worker.clone(), rx, |event| {
            // The frontend uses app-wide listeners. Broadcast once per batch, regardless of
            // how many open windows are interested.
            if let Err(error) = app.emit(event, ()) {
                eprintln!("[{file:?}] emit {event}: {error}");
            }
        }) {
            app.state::<Mutex<FileWatchRegistry>>()
                .lock()
                .unwrap()
                .failed(file, &worker);
            eprintln!("[{file:?}] start file watcher: {error}");
        }
    }) {
        registry.lock().unwrap().failed(file, &tx);
        eprintln!("[{file:?}] spawn file watcher: {error}");
    }
}

fn run_file_watch(
    file: WatchedFile,
    tx: WatchSender,
    rx: mpsc::Receiver<WatchSignal>,
    emit: impl Fn(&'static str),
) -> anyhow::Result<()> {
    use crate::daemon::config_watch::is_file_change;
    use notify::{RecursiveMode, Watcher};
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let event = match result {
            Ok(event) => event,
            Err(error) => {
                eprintln!("[{file:?}] file watcher: {error}");
                return;
            }
        };
        let signal = match file {
            WatchedFile::History if is_file_change(&event, "history.jsonl") => WatchSignal::Changed,
            WatchedFile::History
                if is_file_change(&event, "session-titles.json")
                    || is_file_change(&event, "session-title-history.jsonl") =>
            {
                WatchSignal::Titles
            }
            WatchedFile::Todos if is_file_change(&event, "todos.json") => WatchSignal::Changed,
            _ => return,
        };
        // The receiver closes when the last subscriber leaves.
        let _ = tx.send(signal);
    })?;
    // Watch parents to catch atomic replacements. History also follows session titles.
    let state = crate::paths::state_dir();
    std::fs::create_dir_all(&state)?;
    watcher.watch(&state, RecursiveMode::NonRecursive)?;
    if file == WatchedFile::History {
        watcher.watch(&crate::paths::config_dir(), RecursiveMode::NonRecursive)?;
    }
    let (delay, event) = match file {
        WatchedFile::History => (Duration::from_millis(300), "history-updated"),
        WatchedFile::Todos => (Duration::from_millis(200), "todos-updated"),
    };
    while let Ok(first) = rx.recv() {
        let mut changed = false;
        let mut signal = first;
        loop {
            match signal {
                WatchSignal::Stop => return Ok(()),
                WatchSignal::Changed => changed = true,
                WatchSignal::Titles => {}
            }
            signal = match rx.recv_timeout(delay) {
                Ok(signal) => signal,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            };
        }
        // A full history reload already includes titles.
        emit(if changed {
            event
        } else {
            "history-titles-updated"
        });
    }
    Ok(())
}

#[cfg(test)]
mod file_watch_tests {
    use super::*;

    #[test]
    fn shared_watch_stops_only_after_the_last_distinct_label_and_restarts() {
        let mut registry = FileWatchRegistry::default();
        let (_, first) = registry.subscribe(WatchedFile::Todos, "todos").unwrap();
        for label in ["todos", "settings", "popup", "agents"] {
            assert!(registry.subscribe(WatchedFile::Todos, label).is_none());
        }
        for label in ["todos", "todos", "popup", "settings"] {
            registry.unregister(label);
            assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Empty));
        }
        registry.unregister("agents");
        assert_eq!(first.try_recv(), Ok(WatchSignal::Stop));
        assert!(registry.subscriptions.is_empty());

        let (_, second) = registry.subscribe(WatchedFile::Todos, "todos").unwrap();
        assert_eq!(second.try_recv(), Err(mpsc::TryRecvError::Empty));
        registry.unregister("todos");
        assert_eq!(second.try_recv(), Ok(WatchSignal::Stop));
    }

    #[test]
    fn failed_worker_can_be_replaced_without_losing_existing_subscribers() {
        let mut registry = FileWatchRegistry::default();
        let file = WatchedFile::Todos;
        let (failed, _) = registry.subscribe(file, "agents").unwrap();
        registry.failed(file, &failed);
        assert!(registry.workers.is_empty());
        let (_, replacement) = registry.subscribe(file, "todos").unwrap();
        registry.unregister("todos");
        assert_eq!(replacement.try_recv(), Err(mpsc::TryRecvError::Empty));
        registry.unregister("agents");
        assert_eq!(replacement.try_recv(), Ok(WatchSignal::Stop));
    }

    #[test]
    fn late_startup_failure_cannot_remove_a_reopened_watcher() {
        let mut registry = FileWatchRegistry::default();
        let file = WatchedFile::History;
        let (old, _) = registry.subscribe(file, "history").unwrap();
        registry.unregister("history");
        let (_, reopened) = registry.subscribe(file, "history").unwrap();
        registry.failed(file, &old);
        assert!(registry.subscribe(file, "history").is_none());
        registry.unregister("history");
        assert_eq!(reopened.try_recv(), Ok(WatchSignal::Stop));
    }

    #[test]
    fn history_and_todos_have_independent_lifetimes() {
        let mut registry = FileWatchRegistry::default();
        let (_, history) = registry.subscribe(WatchedFile::History, "history").unwrap();
        let (_, todos) = registry.subscribe(WatchedFile::Todos, "todos").unwrap();
        registry.unregister("history");
        assert_eq!(history.try_recv(), Ok(WatchSignal::Stop));
        assert_eq!(todos.try_recv(), Err(mpsc::TryRecvError::Empty));
        let (_, reopened) = registry.subscribe(WatchedFile::History, "history").unwrap();
        registry.unregister("history");
        registry.unregister("todos");
        assert_eq!(reopened.try_recv(), Ok(WatchSignal::Stop));
        assert_eq!(todos.try_recv(), Ok(WatchSignal::Stop));
    }
}

/// 最小化的 URL query 值百分号编码：仅保留 RFC 3986 unreserved 字符（A-Za-z0-9-._~），
/// 其余字节按 UTF-8 逐字节编码为 `%XX`。用于把项目 key / 名称安全地拼进历史窗口 URL。
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Target for opening or focusing the Agents Console window.
pub(crate) enum AgentsOpenTarget<'a> {
    /// Open or locate an optional session (neutral when `None`).
    Session(Option<&'a str>),
    /// Open the embedded New Task pane with optional preselected project and todo.
    NewTask {
        project: Option<&'a str>,
        todo: Option<&'a str>,
    },
}

/// Buffers `agents-goto` payloads emitted while the newly created `"agents"` window is still
/// booting and has not yet registered its frontend listener via `agents_start_subscription`.
#[derive(Default)]
struct AgentsGotoSlot {
    ready: bool,
    pending: Option<serde_json::Value>,
}

impl AgentsGotoSlot {
    fn reset(&mut self) {
        self.ready = false;
        self.pending = None;
    }

    fn route_or_buffer(&mut self, payload: serde_json::Value) -> Option<serde_json::Value> {
        if self.ready {
            Some(payload)
        } else {
            self.pending = Some(payload);
            None
        }
    }

    fn mark_ready_and_take(&mut self) -> Option<serde_json::Value> {
        self.ready = true;
        self.pending.take()
    }
}

fn agents_goto_slot() -> &'static std::sync::Mutex<AgentsGotoSlot> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<AgentsGotoSlot>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(AgentsGotoSlot::default()))
}

pub(crate) fn reset_agents_goto_state() {
    if let Ok(mut slot) = agents_goto_slot().lock() {
        slot.reset();
    }
}

fn emit_or_buffer_agents_goto<R: tauri::Runtime>(
    w: &tauri::WebviewWindow<R>,
    payload: serde_json::Value,
) {
    let to_emit = agents_goto_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.route_or_buffer(payload));
    if let Some(payload) = to_emit {
        use tauri::Emitter;
        let _ = w.emit("agents-goto", payload);
    }
}

/// Create or focus the Agents Console window (spec D13 / gui-agent-console).
/// `open_target` carries an optional session or embedded New Task target: an existing window is
/// routed via `agents-goto` (buffered until frontend listener readiness), while a new window
/// receives it via URL query parameters. `pin_above_popup` keeps it visible over a pinned popup.
pub(crate) fn create_agents_window<R, M>(
    manager: &M,
    config: &AppConfig,
    open_target: AgentsOpenTarget<'_>,
    target_host: Option<&str>,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    let target_host = target_host.filter(|h| !h.is_empty());
    if let Some(w) = manager.get_webview_window("agents") {
        watch_file(&w, WatchedFile::Todos);
        watch_file(&w, WatchedFile::History);
        focus_existing_auxiliary_window(&w, pin_above_popup);
        match open_target {
            AgentsOpenTarget::Session(session) => {
                let session = session.filter(|s| !s.is_empty());
                if session.is_some() || target_host.is_some() {
                    emit_or_buffer_agents_goto(
                        &w,
                        serde_json::json!({ "session": session, "targetHost": target_host }),
                    );
                }
            }
            AgentsOpenTarget::NewTask { project, todo } => {
                emit_or_buffer_agents_goto(
                    &w,
                    serde_json::json!({
                        "newTask": true,
                        "targetHost": target_host,
                        "project": project.filter(|p| !p.is_empty()),
                        "todo": todo.filter(|t| !t.is_empty()),
                    }),
                );
            }
        }
        return Ok(false);
    }
    reset_agents_goto_state();
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    let mut url = format!("secondary.html?view=agents&lang={}", lang.code());
    if let Some(host) = target_host {
        url.push_str("&targetHost=");
        url.push_str(&urlencode(host));
    }
    match open_target {
        AgentsOpenTarget::Session(session) => {
            if let Some(sid) = session.filter(|s| !s.is_empty()) {
                url.push_str("&session=");
                url.push_str(&urlencode(sid));
            }
        }
        AgentsOpenTarget::NewTask { project, todo } => {
            url.push_str("&newTask=1");
            if let Some(key) = project.filter(|p| !p.is_empty()) {
                url.push_str("&project=");
                url.push_str(&urlencode(key));
            }
            if let Some(id) = todo.filter(|t| !t.is_empty()) {
                url.push_str("&todo=");
                url.push_str(&urlencode(id));
            }
        }
    }
    append_window_effect_query(&mut url, effective_window_effect);
    let kind = AuxWindow::Agents;
    let (restored, initial, minimum) = aux_window_sizes(manager, config, kind)?;
    let builder = WebviewWindowBuilder::new(manager, "agents", WebviewUrl::App(url.clone().into()))
        .title(crate::development::window_title(i18n::tr(
            lang,
            "title.agents",
        )))
        // 双栏控制台（spec gui-agent-console C1）：边栏 + 详情区需要更宽的默认尺寸。
        .inner_size(initial.0, initial.1)
        .min_inner_size(minimum.0, minimum.1)
        .center()
        .always_on_top(pin_above_popup)
        .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    // The sidebar runs up to the top edge, so the traffic lights sit on its heading row as they do in the persistent window.
    #[cfg(target_os = "macos")]
    let builder = builder.traffic_light_position(workspace_traffic_lights());
    let win = build_aux_window(
        manager,
        kind,
        restored,
        apply_surface(builder, window_bg, effective_window_effect),
    )?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    // The embedded New Task form follows the todo list, and the session timeline follows history/title changes.
    watch_file(&win, WatchedFile::Todos);
    watch_file(&win, WatchedFile::History);
    Ok(true)
}

/// 创建（或聚焦已存在的）项目待办窗口（spec todo-whats-next D9）：全局唯一（label `todos`）。
/// `project_override` 为 Some 时窗口预选该项目（经 URL 参数传递）；None 由前端自选默认项目。
/// 实时同步：监听 `todos.json` 变化 → `todos-updated` 事件（daemon 不参与，窗口独立可用）。
/// Neutral opens pass `project_override = None`: an already-open window is only brought forward,
/// and a fresh window starts on the "All todos" overview.
pub(crate) fn create_todos_window<R, M>(
    manager: &M,
    config: &AppConfig,
    project_override: Option<&str>,
    todo: Option<&str>,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    if let Some(w) = manager.get_webview_window("todos") {
        watch_file(&w, WatchedFile::Todos);
        focus_existing_auxiliary_window(&w, pin_above_popup);
        // 已开窗时带新预选项目 → 通知前端切换（与设置窗口 goto-tab 同模式）。
        if let Some(key) = project_override {
            use tauri::Emitter;
            let payload = match todo {
                Some(id) => serde_json::json!({ "project": key, "todo": id }),
                None => serde_json::json!(key),
            };
            let _ = w.emit("todos-goto-project", payload);
        }
        return Ok(false);
    }
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    let mut url = format!("secondary.html?view=todos&lang={}", lang.code());
    if let Some(key) = project_override {
        url.push_str("&project=");
        url.push_str(&urlencode(key));
        if let Some(id) = todo {
            url.push_str("&todo=");
            url.push_str(&urlencode(id));
        }
    }
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    append_window_effect_query(&mut url, effective_window_effect);
    crate::perf::mark_env("todos.win.create");
    let kind = AuxWindow::Todos;
    let (restored, initial, minimum) = aux_window_sizes(manager, config, kind)?;
    let builder = WebviewWindowBuilder::new(manager, "todos", WebviewUrl::App(url.clone().into()))
        .title(crate::development::window_title(i18n::tr(
            lang,
            "title.todos",
        )))
        // Sidebar (about 220 px) + the todo column; below ~640 px wide the sidebar becomes a
        // drawer (spec todo-sync §9.2).
        .inner_size(initial.0, initial.1)
        .min_inner_size(minimum.0, minimum.1)
        .center()
        .always_on_top(pin_above_popup)
        .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let win = build_aux_window(
        manager,
        kind,
        restored,
        apply_surface(builder, window_bg, effective_window_effect),
    )?;
    crate::perf::mark_env("todos.win.built");
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    watch_file(&win, WatchedFile::Todos);
    Ok(true)
}

/// Create or retarget the global native-session Fork window. It is independent from the Agents
/// window's New Task pane, so drafts in either workflow never overwrite the other.
pub(crate) fn create_fork_task_window<R, M>(
    manager: &M,
    config: &AppConfig,
    source_session_id: &str,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    if let Some(window) = manager.get_webview_window("fork-task") {
        use tauri::Emitter;
        let _ = window.emit(
            "forktask-goto",
            serde_json::json!({ "session": source_session_id }),
        );
        focus_existing_auxiliary_window(&window, pin_above_popup);
        return Ok(false);
    }
    let theme = window_theme(config);
    let window_bg = background_for(resolved_theme(config));
    let lang = Lang::resolve(&config.general.language);
    let mut url = format!("secondary.html?view=forktask&lang={}&session=", lang.code());
    url.push_str(&urlencode(source_session_id));
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    append_window_effect_query(&mut url, effective_window_effect);
    let builder =
        WebviewWindowBuilder::new(manager, "fork-task", WebviewUrl::App(url.clone().into()))
            .title(crate::development::window_title(i18n::tr(
                lang,
                "title.forkTask",
            )))
            .inner_size(520.0, 560.0)
            .min_inner_size(440.0, 480.0)
            .center()
            .always_on_top(pin_above_popup)
            .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let window = apply_surface(builder, window_bg, effective_window_effect).build()?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&window, window_effect, window_bg);
    Ok(true)
}

/// 创建（或聚焦已存在的）插话 composer 窗口（spec agent-interject D7）：**每 session 全局唯一**
/// （label 带 session 哈希）。URL 携带 session / agent 家族 / 项目显示名，前端据此渲染头部；
/// `pin_above_popup` 语义同 [`create_settings_window`]。
pub(crate) fn create_interject_window<R, M>(
    manager: &M,
    config: &AppConfig,
    target: &crate::gui_host::InterjectTarget,
    target_host: Option<&str>,
    pin_above_popup: bool,
) -> tauri::Result<bool>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    let label = interject_window_label(&target.session, target_host);
    if let Some(w) = manager.get_webview_window(&label) {
        focus_existing_auxiliary_window(&w, pin_above_popup);
        return Ok(false);
    }
    let theme = window_theme(config);
    let lang = Lang::resolve(&config.general.language);
    let window_bg = background_for(resolved_theme(config));
    let window_effect = config.general.window_effect;
    let effective_window_effect = effective_window_effect(window_effect);
    let url = interject_window_url(
        lang,
        config.general.theme,
        target,
        target_host,
        effective_window_effect,
    );
    let builder = WebviewWindowBuilder::new(manager, &label, WebviewUrl::App(url.clone().into()))
        .title(crate::development::window_title(i18n::tr(
            lang,
            "title.interject",
        )))
        .inner_size(520.0, 340.0)
        .min_inner_size(420.0, 260.0)
        .center()
        .always_on_top(pin_above_popup)
        .theme(theme);
    let builder = lock_window_navigation(builder, manager.config(), &url)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let win = apply_surface(builder, window_bg, effective_window_effect).build()?;
    #[cfg(target_os = "macos")]
    init_overlay_surface(&win, window_effect, window_bg);
    Ok(true)
}

/// 由前端在 `agents-updated` 监听就绪后经命令触发，确保 daemon 一连上推来的首帧立即快照不会
/// 早于监听注册而丢失。
///
/// - **统一 GUI 宿主**（长命进程）：订阅与 agent 窗口生命周期绑定——每次前端挂载都**重启**订阅
///   （让 daemon 重推一帧立即快照，避免长命进程里复用旧订阅而首屏长时间 Loading），窗口关闭即停
///   （释放 daemon 连接，不再把 daemon 续命）。详见 `gui_host::restart_agents_subscription`。
/// - **独立 agents 进程 / 弹窗兜底**（随窗口退出的短命进程）：一次性启动即可（进程退出即停）。
pub(crate) fn start_agents_subscription(app: tauri::AppHandle) {
    if let Some(pending) = agents_goto_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.mark_ready_and_take())
    {
        if let Some(w) = app.get_webview_window("agents") {
            use tauri::Emitter;
            let _ = w.emit("agents-goto", pending);
        }
    }
    if app.try_state::<gui_host::HostState>().is_some() {
        gui_host::restart_agents_subscription(&app);
        return;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    spawn_agents_subscription(app, None);
}

/// 控制台焦点槽：`(当前订阅周期的焦点发送端, 最近一次设置的焦点会话)`。
/// 焦点经订阅连接送达 daemon（spec gui-agent-console C8）；断连重连后按 `.1` 补发恢复。
type AgentsFocusSlot = std::sync::Mutex<(
    Option<tokio::sync::mpsc::UnboundedSender<Option<String>>>,
    Option<String>,
)>;

fn agents_focus_slot() -> &'static AgentsFocusSlot {
    static SLOT: std::sync::OnceLock<AgentsFocusSlot> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new((None, None)))
}

/// 设置控制台焦点会话（None＝取消）：记录以供重连补发，并 best-effort 发给当前订阅周期。
pub(crate) fn set_agents_focus(session_id: Option<String>) {
    let Ok(mut slot) = agents_focus_slot().lock() else {
        return;
    };
    slot.1 = session_id.clone();
    if let Some(tx) = slot.0.as_ref() {
        let _ = tx.send(session_id);
    }
}

/// Subscribe to daemon agent snapshots and emit frontend `agents-updated` events (spec D20).
/// Focused-session detail frames become `agent-detail` events (gui-agent-console spec C8).
/// Reconnect with backoff, starting the daemon when needed and restoring the current focus.
/// A provided `stop` notification terminates the host subscription; otherwise it runs until exit.
pub(crate) fn spawn_agents_subscription(
    app: tauri::AppHandle,
    stop: Option<std::sync::Arc<tokio::sync::Notify>>,
) {
    use crate::ipc::{self, ClientMsg, ServerMsg};
    use tauri::Emitter;
    tauri::async_runtime::spawn(async move {
        loop {
            // 一轮「连接 → 订阅 → 读到断连」+ 退避；与 stop 竞速，stop 触发即退出整个任务。
            let cycle = async {
                if let Ok((mut reader, mut writer)) = crate::client::open_for_subscribe().await {
                    if ipc::write_msg(&mut writer, &ClientMsg::AgentsSubscribe)
                        .await
                        .is_err()
                    {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        return;
                    }
                    // 焦点写任务：登记本周期发送端，补发当前焦点（重连恢复），随后按需转发。
                    let (ftx, mut frx) = tokio::sync::mpsc::unbounded_channel::<Option<String>>();
                    {
                        let Ok(mut slot) = agents_focus_slot().lock() else {
                            return;
                        };
                        if let Some(current) = slot.1.clone() {
                            let _ = ftx.send(Some(current));
                        }
                        slot.0 = Some(ftx);
                    }
                    let writer_task = tokio::spawn(async move {
                        while let Some(session_id) = frx.recv().await {
                            if ipc::write_msg(&mut writer, &ClientMsg::AgentsFocus { session_id })
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                    loop {
                        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                            Ok(Some(ServerMsg::AgentsState { agents, away })) => {
                                let _ = app.emit("agents-updated", agents);
                                // Absent means nothing is set: the console clears its banner.
                                let _ = app.emit("away-updated", away.unwrap_or_default());
                            }
                            Ok(Some(ServerMsg::AgentDetail { detail })) => {
                                let _ = app.emit("agent-detail", detail);
                            }
                            Ok(Some(_)) => {}
                            Ok(None) | Err(_) => break, // 断连 → 跳出去重连。
                        }
                    }
                    writer_task.abort();
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            };
            match &stop {
                Some(s) => {
                    tokio::select! {
                        _ = s.notified() => return,
                        _ = cycle => {}
                    }
                }
                None => cycle.await,
            }
        }
    });
}

/// 原生窗口/webview 底色（与前端 tokens.css `--bg` 对齐）。
fn background_for(theme: tauri::Theme) -> tauri::window::Color {
    match theme {
        tauri::Theme::Dark => tauri::window::Color(30, 30, 30, 255),
        _ => tauri::window::Color(240, 240, 242, 255),
    }
}

pub(crate) fn background_for_theme_name(theme: &str) -> tauri::window::Color {
    let resolved = match theme {
        "light" => tauri::Theme::Light,
        "dark" => tauri::Theme::Dark,
        _ => match dark_light::detect() {
            Ok(dark_light::Mode::Dark) => tauri::Theme::Dark,
            _ => tauri::Theme::Light,
        },
    };
    background_for(resolved)
}

fn window_theme(config: &AppConfig) -> Option<tauri::Theme> {
    match config.general.theme {
        ThemeMode::Light => Some(tauri::Theme::Light),
        ThemeMode::Dark => Some(tauri::Theme::Dark),
        ThemeMode::System => None,
    }
}

#[cfg(target_os = "linux")]
fn page_scale_for<R: tauri::Runtime, M: Manager<R>>(manager: &M) -> f64 {
    linux_dpi::page_scale(manager).get()
}

#[cfg(not(target_os = "linux"))]
fn page_scale_for<R: tauri::Runtime, M: Manager<R>>(_: &M) -> f64 {
    1.0
}

#[cfg(test)]
mod popup_scale_tests {
    use super::*;

    #[test]
    fn configured_css_size_round_trips_without_platform_compounding() {
        for page_scale in [1.25, 1.5] {
            let configured = (560.0, 620.0);
            let native = popup_size::platform_window_size(configured, page_scale, true).unwrap();
            let restored_css = (native.0 / page_scale, native.1 / page_scale);
            assert_eq!(restored_css, configured);
            assert_eq!(
                popup_size::platform_window_size(configured, page_scale, false),
                Some(configured)
            );
        }
        assert_eq!(
            popup_size::platform_window_size((560.0, 620.0), 1.0, true),
            Some((560.0, 620.0))
        );
    }
}

type WindowSize = (f64, f64);

fn aux_window_sizes<R: tauri::Runtime, M: Manager<R>>(
    manager: &M,
    config: &AppConfig,
    kind: AuxWindow,
) -> tauri::Result<(WindowSize, WindowSize, WindowSize)> {
    let restored = popup_size::restored_aux_size_live(kind, &config.channels.popup);
    let page_scale = page_scale_for(manager);
    let fitted = manager
        .app_handle()
        .primary_monitor()
        .ok()
        .flatten()
        .and_then(|monitor| {
            let scale = popup_size::persistence_scale(
                monitor.scale_factor(),
                page_scale,
                cfg!(target_os = "linux"),
            )?;
            let area = monitor.work_area().size;
            let work = (area.width as f64 / scale, area.height as f64 / scale);
            (work.0.is_finite() && work.1.is_finite() && work.0 > 0. && work.1 > 0.)
                .then(|| popup_size::fit_size_to_work_area(restored, kind.min_size(), work))
        })
        .unwrap_or(restored);
    let platform = |size| {
        popup_size::platform_window_size(size, page_scale, cfg!(target_os = "linux")).ok_or_else(
            || {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid auxiliary window size",
                )
            },
        )
    };
    Ok((fitted, platform(fitted)?, platform(kind.min_size())?))
}

fn build_aux_window<R: tauri::Runtime, M: Manager<R>>(
    manager: &M,
    kind: AuxWindow,
    restored: WindowSize,
    builder: WebviewWindowBuilder<'_, R, M>,
) -> tauri::Result<tauri::WebviewWindow<R>> {
    manager
        .state::<std::sync::Mutex<popup_size::AuxSizeMemories>>()
        .lock()
        .unwrap()
        .restoring(kind, restored);
    builder
        .build()
        .inspect_err(|_| forget_aux_size(manager, kind))
}

fn forget_aux_size<R: tauri::Runtime, M: Manager<R>>(manager: &M, kind: AuxWindow) {
    manager
        .state::<std::sync::Mutex<popup_size::AuxSizeMemories>>()
        .lock()
        .unwrap()
        .forget(kind);
}

fn aux_window_size_eligible(window: &tauri::Window) -> bool {
    if window
        .app_handle()
        .try_state::<gui_host::HostState>()
        .is_some_and(|host| !host.config().channels.popup.remember_size)
    {
        return false;
    }
    popup_preview::is_live_resize(window)
        && window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(true)
        && !window.is_maximized().unwrap_or(true)
        && !window.is_fullscreen().unwrap_or(true)
}

fn aux_persistence_scales(window: &tauri::Window) -> Option<(f64, f64)> {
    if !aux_window_size_eligible(window) {
        return None;
    }
    let native_scale = window.scale_factor().ok()?;
    let page_scale = page_scale_for(window);
    let scale = popup_size::persistence_scale(native_scale, page_scale, cfg!(target_os = "linux"))?;
    let rounding =
        popup_size::min_rounding_scale(native_scale, page_scale, cfg!(target_os = "linux"))?;
    Some((scale, rounding))
}

fn persist_history_size(window: &tauri::Window, event_size: tauri::PhysicalSize<u32>) {
    let Some(projected) = popup_preview::resized(window, event_size) else {
        return;
    };
    let Some((scale, rounding)) = aux_persistence_scales(window) else {
        return;
    };
    let remembered = window
        .state::<std::sync::Mutex<popup_size::AuxSizeMemories>>()
        .lock()
        .unwrap()
        .observe(AuxWindow::History, projected.main, scale, rounding, true);
    if remembered.is_some() || projected.preview.is_some() {
        popup_size::schedule_aux_geometry(AuxWindow::History, remembered, projected.preview);
    }
}

fn persist_aux_window_size(
    window: &tauri::Window,
    kind: AuxWindow,
    event_size: tauri::PhysicalSize<u32>,
) {
    let Some((scale, rounding)) = aux_persistence_scales(window) else {
        return;
    };
    let current = window.inner_size().ok() == Some(event_size);
    let remembered = window
        .state::<std::sync::Mutex<popup_size::AuxSizeMemories>>()
        .lock()
        .unwrap()
        .observe(
            kind,
            (event_size.width, event_size.height),
            scale,
            rounding,
            current,
        );
    if remembered.is_some() {
        popup_size::schedule_aux_geometry(kind, remembered, None);
    }
}

/// Persist normal, visible popup geometry; lifecycle events must not poison shared preferences.
fn persist_popup_size(window: &tauri::Window, event_size: tauri::PhysicalSize<u32>) {
    let app = window.app_handle();
    let presented = app
        .try_state::<popup_inbox::Inbox>()
        .is_some_and(|inbox| inbox.presented() || inbox.persistent())
        || app
            .try_state::<GuiBridge>()
            .is_some_and(|bridge| bridge.presented.load(Ordering::SeqCst) && !bridge.is_done());
    if !presented
        || !window.is_visible().unwrap_or(false)
        || window.is_minimized().unwrap_or(true)
        || (window.is_maximized().unwrap_or(true)
            && app.try_state::<popup_inbox::Inbox>().is_none())
    {
        return;
    }
    if let (Ok(size), Ok(native_scale)) = (window.inner_size(), window.scale_factor()) {
        let Some(scale) = popup_size::persistence_scale(
            native_scale,
            page_scale_for(app),
            cfg!(target_os = "linux"),
        ) else {
            return;
        };
        let Some(projected) = popup_preview::resized(window, event_size) else {
            return;
        };
        // Queued creation/restore events can arrive after presentation. Only observe the
        // current geometry, never a stale event paired with a newer native window state.
        let remembered = app
            .state::<std::sync::Mutex<popup_size::SizeMemory>>()
            .lock()
            .unwrap()
            .observe(projected.main, scale, size == event_size);
        if remembered.is_none() && projected.preview.is_none() {
            return;
        }
        // Persist remembered popup geometry off the UI thread into `state/uistate.json` so live
        // window drags never rewrite `config.json` or trigger config_watch / Keychain reloads.
        popup_size::schedule_remembered_geometry(remembered, projected.preview);
    }
}

/// 静默 GUI 事件循环期间的系统噪音日志：把进程 stderr 重定向到 /dev/null，
/// 同时保存原始 stderr 句柄，供我们自己的错误信息照常输出。
#[cfg(unix)]
mod stderr_redirect {
    use std::sync::atomic::{AtomicI32, Ordering};

    static SAVED: AtomicI32 = AtomicI32::new(-1);

    pub fn silence() {
        unsafe {
            let saved = libc::dup(libc::STDERR_FILENO);
            if saved < 0 {
                return;
            }
            let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if devnull < 0 {
                libc::close(saved);
                return;
            }
            libc::dup2(devnull, libc::STDERR_FILENO);
            libc::close(devnull);
            SAVED.store(saved, Ordering::SeqCst);
        }
    }

    pub fn eprintln_real(msg: &str) {
        let fd = SAVED.load(Ordering::SeqCst);
        let line = format!("{}\n", msg);
        if fd >= 0 {
            unsafe {
                libc::write(fd, line.as_ptr() as *const libc::c_void, line.len());
            }
        } else {
            eprint!("{}", line);
        }
    }
}

#[cfg(not(unix))]
mod stderr_redirect {
    pub fn silence() {}
    pub fn eprintln_real(msg: &str) {
        eprintln!("{}", msg);
    }
}

#[cfg(test)]
mod material_overlay_tests {
    use super::*;
    use crate::config::ThemeMode;

    #[test]
    fn transparent_overlay_filter_excludes_mini_flight_and_away_capsule() {
        assert!(is_transparent_overlay_window(inbox_window::LABEL));
        assert!(is_transparent_overlay_window(inbox_flight::LABEL));
        assert!(is_transparent_overlay_window(&inbox_peek::label(0)));
        assert!(is_transparent_overlay_window(away_capsule::LABEL));
        assert!(!is_transparent_overlay_window("popup"));
        assert!(!is_transparent_overlay_window("settings"));
        assert!(!is_transparent_overlay_window("agents"));
    }

    #[test]
    fn development_and_interject_urls_include_explicit_theme_query() {
        assert_eq!(
            development_window_url(Lang::En, ThemeMode::Dark),
            "secondary.html?view=development&lang=en&theme=dark"
        );
        assert_eq!(
            development_window_url(Lang::Zh, ThemeMode::Light),
            "secondary.html?view=development&lang=zh&theme=light"
        );
        assert_eq!(
            development_window_url(Lang::En, ThemeMode::System),
            "secondary.html?view=development&lang=en"
        );

        let target = crate::gui_host::InterjectTarget {
            session: "sess-1".to_string(),
            agent: Some("codex".to_string()),
            cwd: Some("/Users/me/SampleApp".to_string()),
        };
        let dark = interject_window_url(
            Lang::En,
            ThemeMode::Dark,
            &target,
            Some("mac-a"),
            WindowEffect::Solid,
        );
        assert!(dark.starts_with(
            "secondary.html?view=interject&lang=en&session=sess-1&targetHost=mac-a&kind=codex&project=SampleApp&theme=dark"
        ));
        let light = interject_window_url(
            Lang::Zh,
            ThemeMode::Light,
            &target,
            None,
            WindowEffect::Solid,
        );
        assert!(light.contains("&theme=light"));
        let system = interject_window_url(
            Lang::En,
            ThemeMode::System,
            &target,
            Some("mac-a"),
            WindowEffect::Solid,
        );
        assert!(!system.contains("&theme="));
    }

    #[test]
    fn agents_goto_slot_buffers_until_listener_ready_and_flushes_latest() {
        let mut slot = AgentsGotoSlot::default();
        assert!(slot
            .route_or_buffer(serde_json::json!({ "newTask": true, "project": "/a" }))
            .is_none());
        // A newer target arriving before listener readiness supersedes the earlier buffered one.
        assert!(slot
            .route_or_buffer(serde_json::json!({ "newTask": true, "project": "/b" }))
            .is_none());

        let flushed = slot.mark_ready_and_take();
        assert_eq!(
            flushed,
            Some(serde_json::json!({ "newTask": true, "project": "/b" }))
        );
        assert!(slot.mark_ready_and_take().is_none());

        // Once ready, subsequent payloads route immediately without buffering.
        let immediate = slot.route_or_buffer(serde_json::json!({ "session": "s-1" }));
        assert_eq!(immediate, Some(serde_json::json!({ "session": "s-1" })));

        slot.reset();
        assert!(slot
            .route_or_buffer(serde_json::json!({ "newTask": true }))
            .is_none());
    }
}
