//! 前端可调用的 Tauri 命令（弹窗模式）。

use crate::app::AppState;
use crate::config::{AppConfig, ThemeMode, WindowEffect};
use crate::models::{InteractionRequest, QuestionAnswer};
use crate::telegram::TelegramClient;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

async fn blocking_command<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// 弹窗初始化负载：请求内容 + 主题 + 是否置顶（前端据此套用样式、初始化导航栏）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupInit {
    caller_cwd: Option<String>,
    /// Current interaction. A prewarmed helper returns `None` until it is assigned.
    interaction: Option<InteractionRequest>,
    /// Native edit intent used only by the local permission popup.
    popup_edit: Option<Box<crate::permission_diff::PermissionEditIntent>>,
    theme: String,
    always_on_top: bool,
    /// 标题来源名：「Question from {source_name}」。可经环境变量定制。
    source_name: String,
    /// 来源 workspace 完整路径（git 仓库根 / 回退 cwd）；hover 标题区显示用。空则前端隐藏该元素。
    project: String,
    /// workspace 目录名（`project` 的 basename），标题区展示用。
    project_name: String,
    /// 发起本次提问的 agent 家族（claude/codex/cursor/grok）；None 则不显示 agent badge。
    agent_kind: Option<String>,
    /// 发起本次提问的 agent 进程 pid；前端「聚焦终端」用。
    agent_pid: Option<u32>,
    /// 已严格匹配到 Agent 状态窗口活动记录的会话 ID；None 时不显示快捷入口。
    agent_console_session_id: Option<String>,
    /// Trusted native session for per-request session metadata.
    agent_session_id: Option<String>,
    agent_session_title: Option<String>,
    /// 界面语言原始值（`auto`/`en`/`zh`）。让弹窗直接据此 `applyLanguage`，免去前端再走 `get_settings()`
    /// （钥匙串）。`auto` 由前端解析为系统语言。
    language: String,
    /// 语音识别语言（BCP-47，如 `zh-CN`；`auto` 跟随系统）。来自内存态配置，无钥匙串。
    speech_language: String,
    /// 语音输入快捷键（规范串如 `cmd+d`；空串=关闭）。来自内存态配置，无钥匙串。
    speech_shortcut: String,
    /// 提交快捷键：`cmdEnter`（⌘/Ctrl+Enter）或 `enter`（裸 Enter）。
    popup_submit_key: String,
    /// 多问题弹窗是否纵向同时显示所有问题（默认开；关 = 旧版一次一题）。
    vertical_questions: bool,
    /// 性能埋点是否开启（helper 进程收到了 `ASKHUMAN_PERF_ID`）；前端据此决定是否上报 perf 标记。
    perf: bool,
    /// 性能测试：画完首帧后自动取消弹窗（仅 harness 用）。
    perf_autodismiss: bool,
    /// 方案6：本进程是否为预热弹窗（窗口起始隐藏）。为真时前端在内容绘制完成后调 `popup_show_window`
    /// 让后端上屏（延后 show）；冷路径为假（窗口已在 setup 中显示）。
    warm: bool,
    /// 提问创建时刻（epoch 毫秒）：弹窗据此显示相对时间（几秒/分钟/小时前），超过一天显示绝对时间。
    /// 0 表示未知（非弹窗窗口）。
    created_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<crate::ipc::PopupOrigin>,
    kind: crate::ipc::PopupRequestKind,
}

#[tauri::command]
pub fn popup_init(
    app: AppHandle,
    state: State<AppState>,
    request_id: Option<String>,
) -> Result<PopupInit, String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let show = inbox.request(
            request_id
                .as_deref()
                .ok_or("shared popup requires a request ID")?,
        )?;
        let cfg = AppConfig::load_without_secrets();
        let project_name = match show.origin.as_ref() {
            Some(crate::ipc::PopupOrigin::Remote(origin)) if !origin.display_project.is_empty() => {
                origin.display_project.clone()
            }
            _ => crate::project::display_name(&show.project),
        };
        let language = if show.lang.is_empty() {
            cfg.general.language.clone()
        } else {
            show.lang
        };
        return Ok(PopupInit {
            caller_cwd: show.caller_cwd,
            interaction: Some(show.interaction),
            popup_edit: show.popup_edit,
            theme: theme_str(cfg.general.theme),
            always_on_top: cfg.general.always_on_top,
            source_name: show.source,
            project_name,
            project: show.project,
            agent_kind: show.agent_kind,
            agent_pid: show.agent_pid,
            agent_console_session_id: show.agent_console_session_id,
            agent_session_id: show.agent_session_id,
            agent_session_title: show.agent_session_title,
            language,
            speech_language: cfg.general.speech_language.clone(),
            speech_shortcut: cfg.general.speech_shortcut.clone(),
            popup_submit_key: cfg.general.popup_submit_key.as_str().into(),
            vertical_questions: cfg.experimental.vertical_questions,
            perf: !show.perf_id.is_empty(),
            perf_autodismiss: show.perf_autodismiss,
            warm: true,
            created_at_ms: show.created_at_ms,
            origin: show.origin,
            kind: show.kind,
        });
    }
    // 方案6 预热弹窗：内容来自领用槽（`WarmPopup.show`）——`Some`=已领用、`None`=待命（request 返回 null，
    // 前端等 `popup-show` 唤醒后再 pull）。冷 helper 的内容在构建时已注入 `AppState`。
    // language：预热弹窗进程长期存活、`state.config` 可能滞后，故领用时优先用 `Show.lang`（已解析的
    // en/zh）；其余路径用本进程 config 的原始值（auto/en/zh）。
    let default_lang = state.config.general.language.clone();
    let (
        interaction,
        popup_edit,
        source,
        project,
        agent_kind,
        agent_pid,
        agent_console_session_id,
        language,
        warm,
        created_at_ms,
        agent_session_id,
        agent_session_title,
        caller_cwd,
    ) = if let Some(w) = app.try_state::<crate::app::WarmPopup>() {
        match w.show.lock().ok().and_then(|g| g.clone()) {
            Some(s) => (
                Some(s.interaction),
                s.popup_edit,
                s.source,
                s.project,
                s.agent_kind,
                s.agent_pid,
                s.agent_console_session_id,
                s.lang,
                true,
                s.created_at_ms,
                s.agent_session_id,
                s.agent_session_title,
                s.caller_cwd,
            ),
            None => (
                None,
                None,
                String::new(),
                String::new(),
                None,
                None,
                None,
                default_lang,
                true,
                0,
                None,
                None,
                None,
            ),
        }
    } else {
        (
            Some(state.interaction.clone()),
            state.popup_edit.clone(),
            state.source.clone(),
            state.project.clone(),
            state.agent_kind.clone(),
            state.agent_pid,
            state.agent_console_session_id.clone(),
            default_lang,
            false,
            state.created_at_ms,
            state.agent_session_id.clone(),
            state.agent_session_title.lock().unwrap().clone(),
            state.caller_cwd.clone(),
        )
    };
    // 预热进程长存、`state.config` 可能滞后：领用时按最新 config 取主题/置顶/语音（无钥匙串）；
    // 刚 spawn 的冷 helper 直接使用本进程 config。
    let fresh = if warm {
        Some(AppConfig::load_without_secrets())
    } else {
        None
    };
    let cfg = fresh.as_ref().unwrap_or(&state.config);

    let project_name = crate::project::display_name(&project);
    Ok(PopupInit {
        caller_cwd,
        interaction,
        popup_edit,
        theme: theme_str(cfg.general.theme),
        always_on_top: cfg.general.always_on_top,
        // Popup helper source metadata is supplied by the daemon.
        source_name: source,
        project,
        project_name,
        agent_kind,
        agent_pid,
        agent_console_session_id,
        agent_session_id,
        agent_session_title,
        language,
        speech_language: cfg.general.speech_language.clone(),
        speech_shortcut: cfg.general.speech_shortcut.clone(),
        popup_submit_key: cfg.general.popup_submit_key.as_str().to_string(),
        vertical_questions: cfg.experimental.vertical_questions,
        perf: !crate::perf::effective_id().is_empty(),
        perf_autodismiss: crate::perf::autodismiss(),
        warm,
        created_at_ms,
        origin: None,
        kind: crate::ipc::PopupRequestKind::Ask,
    })
}

#[tauri::command]
pub fn popup_inbox_init(app: AppHandle) -> Result<crate::app::popup_inbox::Snapshot, String> {
    Ok(app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .snapshot())
}

fn hover_init(
    app: AppHandle,
    state: State<AppState>,
    request_id: Option<String>,
) -> Result<PopupInit, String> {
    if app.try_state::<crate::app::popup_inbox::Inbox>().is_none() {
        let bridge = app
            .try_state::<crate::app::GuiBridge>()
            .ok_or("not a popup window")?;
        if bridge.is_done()
            || request_id
                .as_deref()
                .is_none_or(|id| id != bridge.request_id())
        {
            return Err("popup request identity changed".into());
        }
    }
    popup_init(app, state, request_id)
}

#[tauri::command]
pub async fn popup_agent_info(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: Option<String>,
) -> Result<crate::agents::session_info::SessionInfo, String> {
    let init = hover_init(app, state, request_id)?;
    let identity = init
        .agent_kind
        .as_deref()
        .and_then(crate::agents::AgentKind::parse)
        .zip(init.agent_session_id);
    tauri::async_runtime::spawn_blocking(move || {
        let Some((kind, session_id)) = identity else {
            return crate::agents::session_info::SessionInfo::default();
        };
        type Cache = HashMap<
            (crate::agents::AgentKind, String),
            (Instant, crate::agents::session_info::SessionInfo),
        >;
        static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        let key = (kind, session_id);
        if let Some((_, value)) = cache
            .lock()
            .unwrap()
            .get(&key)
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(2))
        {
            return value.clone();
        }
        let value = crate::agents::session_info::resolve(kind, &key.1);
        let mut cache = cache.lock().unwrap();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), value.clone()));
        value
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn popup_project_info(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: Option<String>,
) -> Result<crate::project_info::GitInfo, String> {
    let project = hover_init(app, state, request_id)?.project;
    tauri::async_runtime::spawn_blocking(move || {
        type Cache = HashMap<String, (Instant, crate::project_info::GitInfo)>;
        static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some((_, value)) = cache
            .lock()
            .unwrap()
            .get(&project)
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(2))
        {
            return value.clone();
        }
        let value = crate::project_info::read(std::path::Path::new(&project));
        let mut cache = cache.lock().unwrap();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(project, (Instant::now(), value.clone()));
        value
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn popup_open_terminal(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: Option<String>,
    target: String,
) -> Result<(), String> {
    let init = hover_init(app, state, request_id)?;
    let path = match target.as_str() {
        "project" => Some(init.project),
        "caller" => init.caller_cwd,
        _ => return Err("unknown popup directory".into()),
    }
    .ok_or("directory unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::project_info::open_terminal(std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn popup_inbox_rows(
    window: tauri::WebviewWindow,
    rows: Vec<Vec<String>>,
) -> Result<(), String> {
    if window.label() != "popup" {
        return Err("inbox rows are only available to the popup".into());
    }
    window
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .update_rows(rows)
}

/// `page`: the other requests the popup shows on the same page as `request_id` (a session's notes);
/// they are as active as it is until another request is activated.
#[tauri::command]
pub async fn popup_inbox_activate(
    app: AppHandle,
    request_id: String,
    page: Option<Vec<String>>,
) -> Result<(), String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    inbox.request(&request_id)?;
    #[cfg(target_os = "macos")]
    if let Some(window) = app.get_webview_window("popup") {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = crate::macos_attachment_preview::update_view(
                &window.as_ref().window(),
                "",
                None,
                None,
                None,
                false,
            );
            let _ = tx.send(());
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?;
    }
    inbox.activate_page(&request_id, page.as_deref().unwrap_or_default())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn popup_inbox_layout(
    window: tauri::Window,
    sidebar: bool,
    sidebar_width: Option<f64>,
    preview: bool,
    main_extent: Option<f64>,
    collapsed: Option<crate::app::popup_inbox_geometry::Mini>,
    dragging: Option<bool>,
    avoid_in_window_preview: Option<bool>,
    reuse_only: Option<bool>,
) -> Result<crate::app::popup_inbox_geometry::Allocation, String> {
    use crate::app::popup_inbox_geometry::{Form, Request};
    if window.label() != "popup"
        || window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_none()
    {
        return Err("shared Popup is unavailable".into());
    }
    crate::app::popup_inbox_geometry::prepare(
        &window,
        Request {
            sidebar: Some(sidebar),
            preview: Some(preview),
            sidebar_width,
            main_extent,
            // The page states the form it wants every time: a small window size asks for the
            // small window, none asks for the expanded one.
            form: collapsed.map_or(Form::Expanded, Form::Collapsed),
            dragging: dragging.unwrap_or(false),
            home: false,
            avoid_in_window_preview: avoid_in_window_preview.unwrap_or(false),
            reuse_only: reuse_only.unwrap_or(false),
        },
    )
    .await
}
#[tauri::command]
pub async fn popup_inbox_resize_sidebar(
    window: tauri::Window,
    width: f64,
    finished: bool,
) -> Result<crate::app::popup_inbox_geometry::Allocation, String> {
    if window.label() != "popup"
        || window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_none()
    {
        return Err("shared Popup is unavailable".into());
    }
    crate::app::popup_inbox_geometry::resize_sidebar(&window, width, finished).await
}
#[tauri::command]
pub async fn popup_inbox_resize_preview(
    window: tauri::Window,
    request_id: String,
    main_extent: f64,
    finished: bool,
) -> Result<crate::app::popup_inbox_geometry::Allocation, String> {
    if window.label() != "popup"
        || window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_none()
    {
        return Err("shared Popup is unavailable".into());
    }
    crate::app::popup_inbox_geometry::resize_preview(&window, &request_id, main_extent, finished)
        .await
}
#[tauri::command]
pub async fn popup_inbox_commit(
    window: tauri::Window,
    revision: u64,
    animation: Option<crate::app::popup_inbox_geometry::Animation>,
) -> Result<crate::app::popup_inbox_geometry::Allocation, String> {
    if window.label() != "popup"
        || window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_none()
    {
        return Err("shared Popup is unavailable".into());
    }
    crate::app::popup_inbox_geometry::commit_frame(&window, revision, animation).await
}
#[tauri::command]
pub async fn popup_inbox_finish(
    window: tauri::Window,
    revision: u64,
    arrival: bool,
) -> Result<crate::app::popup_inbox_geometry::Allocation, String> {
    if window.label() != "popup"
        || window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_none()
    {
        return Err("shared Popup is unavailable".into());
    }
    crate::app::popup_inbox_geometry::finish(&window, revision, arrival).await
}
/// Whether the Popup Host is the active application right now. Asking also starts the `popup-app-active` events, so
/// the shared popup page asks once after it listens (answer-later "peek", spec C23).
#[tauri::command]
pub async fn popup_app_active(app: AppHandle) -> Result<bool, String> {
    let window = app
        .get_webview_window("popup")
        .ok_or("popup window is unavailable")?;
    crate::app::popup_activation::start(&app, &window).await
}
#[tauri::command]
pub async fn open_inbox() -> Result<(), String> {
    crate::client::open_inbox().await
}

#[tauri::command]
pub async fn popup_inbox_idle(app: AppHandle) -> Result<(), String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if inbox.end_round(&app) || !inbox.begin_idle(&app) {
        return Ok(());
    }
    if !inbox.persistent() {
        if let Some(window) = app.get_webview_window("popup") {
            crate::app::popup_inbox_geometry::reset(&window.as_ref().window()).await?;
        }
    }
    inbox.settle_mode(&app);
    inbox.announce_idle();
    Ok(())
}

/// The page's reply to a `popup-inbox-terminal` event that asked for the draft (spec
/// `popup-draft-on-cancel` D5): what the card held when its caller went away, or `None` when it
/// held nothing or was already gone. Always settles the host's record of that request, so nothing
/// waits on a page that has nothing to give. A report for a request the host is not keeping a
/// draft for (late, repeated) is ignored.
#[tauri::command]
pub async fn popup_inbox_draft(
    app: AppHandle,
    request_id: String,
    draft: Option<crate::app::popup_draft::DraftSave>,
) -> Result<(), String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    let Some(key) = inbox.pending_draft(&request_id) else {
        return Ok(());
    };
    if let Some(save) = draft {
        let id = request_id.clone();
        let lang = crate::i18n::Lang::current();
        let kept = tauri::async_runtime::spawn_blocking(move || {
            crate::app::popup_draft::keep(&id, key, save, lang)
        })
        .await
        .unwrap_or(false);
        crate::daemon::lifecycle::log_runtime_event(
            "popup_host",
            if kept { "draft_kept" } else { "draft_not_kept" },
            Some(&request_id),
        );
    }
    inbox.settle_draft(&request_id);
    Ok(())
}

/// A new card asks whether an abandoned ask of the same session and question left a draft for it
/// (spec `popup-draft-on-cancel` D6). `None` when there is nothing to load: the card names no
/// session, nothing matches, or the draft was taken already. The card that was closed a moment ago
/// may still be handing its draft to the history, so a draft being kept under the same question is
/// waited for first (bounded, event-driven).
#[tauri::command]
pub async fn popup_draft_claim(
    app: AppHandle,
    request_id: String,
) -> Result<Option<crate::app::popup_draft::DraftLoad>, String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    let Some(key) = inbox
        .request(&request_id)?
        .draft_key
        .filter(|key| key.session_key.is_some())
    else {
        return Ok(None);
    };
    inbox.drafts_kept(Some(&key)).await;
    let id = request_id.clone();
    let loaded =
        tauri::async_runtime::spawn_blocking(move || crate::app::popup_draft::claim(&key, &id))
            .await
            .map_err(|error| error.to_string())?;
    if loaded.is_some() {
        crate::daemon::lifecycle::log_runtime_event(
            "popup_host",
            "draft_loaded",
            Some(&request_id),
        );
    }
    Ok(loaded)
}

#[tauri::command]
pub fn popup_inbox_reload(app: AppHandle) -> Result<(), String> {
    app.try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .request_reload()
}

#[tauri::command]
pub async fn popup_inbox_reload_commit(
    app: AppHandle,
    handoff_id: String,
    snapshot: Option<crate::app::popup_reload::ReloadSnapshotInput>,
) -> Result<(), String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.pending_reload(&handoff_id) {
        return Ok(());
    }
    crate::app::popup_size::flush_pending_geometry();
    let window_geom = app
        .get_webview_window("popup")
        .and_then(|w| crate::app::popup_inbox_geometry::capture_reload_geometry(&w));
    let ok = match snapshot {
        Some(mut snapshot) => {
            if let Some(view) = snapshot.view.workspace.as_mut() {
                crate::app::inbox_window::capture(&app, view);
            }
            let id = handoff_id.clone();
            let lang = crate::i18n::Lang::current();
            match tauri::async_runtime::spawn_blocking(move || {
                crate::app::popup_reload::write_handoff(&id, snapshot, window_geom, lang)
            })
            .await
            {
                Ok(Ok(())) => true,
                Ok(Err(error)) => {
                    crate::daemon::lifecycle::log_runtime_event(
                        "popup_host",
                        "reload_handoff_write_failed",
                        Some(&error),
                    );
                    false
                }
                Err(error) => {
                    crate::daemon::lifecycle::log_runtime_event(
                        "popup_host",
                        "reload_handoff_task_failed",
                        Some(&error.to_string()),
                    );
                    false
                }
            }
        }
        None => false,
    };
    inbox.finish_reload_commit(handoff_id, ok)
}

#[tauri::command]
pub fn popup_reload_draft_take(
    app: AppHandle,
    request_id: String,
) -> Result<Option<crate::app::popup_reload::ReloadDraftPayload>, String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    Ok(inbox.take_reload_draft(&request_id))
}

#[tauri::command]
pub async fn enrich_permission_diff(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: String,
) -> Result<crate::permission_diff::PermissionDiffModel, String> {
    let (current_id, intent) =
        if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
            let show = inbox.request(&request_id)?;
            (show.request_id, show.popup_edit)
        } else if let Some(warm) = app.try_state::<crate::app::WarmPopup>() {
            let show = warm
                .show
                .lock()
                .map_err(|_| "permission diff state unavailable".to_string())?
                .clone()
                .ok_or_else(|| "permission diff request is not assigned".to_string())?;
            (show.request_id, show.popup_edit)
        } else {
            let id = state
                .interaction
                .confirm()
                .map(|request| request.id.clone())
                .ok_or_else(|| "permission diff requires a confirmation".to_string())?;
            (id, state.popup_edit.clone())
        };
    if current_id != request_id {
        return Err("permission diff request changed".to_string());
    }
    let intent = *intent.ok_or_else(|| "permission diff is unavailable".to_string())?;
    let paths = crate::permission_diff::safety::operation_paths(&intent);
    if paths.is_empty() {
        return Ok(crate::permission_diff::worker::fallback_model(
            &intent,
            &request_id,
            crate::permission_diff::SnapshotStatus::Unsupported,
        ));
    }
    let protected_paths = crate::permission_diff::safety::protected_paths(&intent);
    if protected_paths.len() >= paths.len() {
        return Ok(crate::permission_diff::worker::fallback_model(
            &intent,
            &request_id,
            crate::permission_diff::SnapshotStatus::ProtectedPath,
        ));
    }
    let input = crate::permission_diff::PermissionDiffWorkerInput {
        request_id: request_id.clone(),
        intent: intent.clone(),
        protected_paths,
    };
    match crate::permission_diff::worker::spawn_worker(input).await {
        Ok(output) if output.request_id == request_id => Ok(output.model),
        Ok(_) => Err("permission diff worker returned a stale result".to_string()),
        Err(status) => Ok(crate::permission_diff::worker::fallback_model(
            &intent,
            &request_id,
            status,
        )),
    }
}

/// Report that popup content and its hidden native window are ready. The daemon replies with the
/// authoritative foreground/background presentation after cross-process focus arbitration.
#[tauri::command]
pub fn popup_show_window(app: AppHandle, request_id: Option<String>) {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        if let Some(id) = request_id.filter(|id| inbox.request(id).is_ok()) {
            let _ = inbox.send(crate::ipc::ClientMsg::PopupReady {
                request_id: id,
                window_number: None,
            });
        }
        return;
    }
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        let window_number = {
            #[cfg(target_os = "macos")]
            {
                app2.get_webview_window("popup")
                    .and_then(|window| window.ns_window().ok())
                    .and_then(crate::macos_window_order::window_number)
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        };
        if let Some(bridge) = app2.try_state::<crate::app::GuiBridge>() {
            bridge.send_popup_ready(window_number);
        }
    });
}

/// 前端性能埋点回传：把某阶段标记写入 `perf.log`（关联 id 取自 helper 进程的 `ASKHUMAN_PERF_ID`）。
/// `ts` 为前端 `Date.now()`（epoch ms），使时间反映页面而非 IPC 往返；省略则用当前时间。
/// 埋点关闭（无关联 id）时为 no-op。
#[tauri::command]
pub fn perf_mark(app: AppHandle, stage: String, ts: Option<f64>) {
    let id = crate::perf::effective_id();
    match ts {
        Some(t) => crate::perf::mark_at(&id, &stage, t as u128),
        None => crate::perf::mark(&id, &stage),
    }
    // Todos-window harness (`scripts/perf-todos-window.mjs`): close the window once the first
    // paint is on record so the next run opens a fresh one.
    if stage == "todos.fe.firstPaint" && !id.is_empty() && crate::perf::autodismiss() {
        if let Some(window) = app.get_webview_window("todos") {
            let _ = window.close();
        }
    }
}

/// 解析某 agent pid 所在终端类型（`apple-terminal`/`iterm2`/…）。**刻意独立于 `popup_init` + 异步**：
/// `terminal_kind` 要沿进程链跑多次 `ps`（数十毫秒级），放进 `popup_init` 会拖慢弹窗首屏、露出「加载中」。
/// 方案5(b) 起 agent pid 由 daemon 异步 walk 后经 `agent-resolved` 事件下发（不再随 `popup_init`），前端
/// 拿到 pid 后调用本命令把 badge 升级成「可点 + ↗」。`pid==0` / 探测不到 → None。
#[tauri::command]
pub async fn popup_agent_terminal(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    tauri::async_runtime::spawn_blocking(move || {
        crate::agents::detect::terminal_kind(pid).map(|s| s.to_string())
    })
    .await
    .ok()
    .flatten()
}

/// 调用方 agent 的异步解析结果（方案5/b）：daemon 经 `AgentResolved` 后推、GUI Helper 缓存进程内一份，
/// 供弹窗挂载时拉取初值（规避「事件早于前端监听」竞态，与自更新态同模式）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushedAgent {
    pub kind: Option<String>,
    pub pid: Option<u32>,
    pub launch_id: Option<String>,
    /// The last mode supplied for a note; ordinary asks omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_mode: Option<crate::models::ReplyMode>,
}

static PUSHED_AGENT: std::sync::OnceLock<std::sync::Mutex<PushedAgent>> =
    std::sync::OnceLock::new();

fn pushed_agent_slot() -> &'static std::sync::Mutex<PushedAgent> {
    PUSHED_AGENT.get_or_init(|| std::sync::Mutex::new(PushedAgent::default()))
}

/// GUI Helper 收到 daemon 的 `AgentResolved` 后写入此缓存（供弹窗挂载拉取初值 + 后续事件实时更新）。
pub fn set_pushed_agent(mut agent: PushedAgent) {
    if let Ok(mut slot) = pushed_agent_slot().lock() {
        // A later identity-only push still belongs to the same independent popup.
        agent.reply_mode = agent.reply_mode.or(slot.reply_mode);
        *slot = agent;
    }
}

/// 弹窗挂载时拉取「已推送的调用方 agent 解析结果」初值（之后变化经 `agent-resolved` 事件实时更新）。
#[tauri::command]
pub fn popup_agent_resolved(
    app: AppHandle,
    request_id: Option<String>,
) -> Result<PushedAgent, String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let show = inbox.request(
            request_id
                .as_deref()
                .ok_or("shared popup requires a request ID")?,
        )?;
        return Ok(PushedAgent {
            reply_mode: show.interaction.ask().and_then(|ask| ask.reply_mode),
            kind: show.agent_kind,
            pid: show.agent_pid,
            launch_id: inbox.launch_id(&show.request_id),
        });
    }
    Ok(pushed_agent_slot()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default())
}

// ===== 项目级待办队列（spec todo-whats-next D7/D9）：直读直写 todos.json，无 daemon 依赖 =====

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoAttachmentView {
    id: String,
    name: String,
    size: u64,
    is_image: bool,
    source_path: String,
    path: String,
    storage: crate::todo_attachments::TodoAttachmentStorage,
    available: bool,
}

impl From<&crate::todo_attachments::TodoAttachment> for TodoAttachmentView {
    fn from(attachment: &crate::todo_attachments::TodoAttachment) -> Self {
        Self {
            id: attachment.id.clone(),
            name: attachment.name.clone(),
            size: attachment.size,
            is_image: attachment.is_image,
            source_path: attachment.source_path.clone(),
            path: attachment.path.clone(),
            storage: attachment.storage,
            available: attachment.available(),
        }
    }
}

/// The Agent working on a todo, as the window labels the row (docs/specs/todo-collaboration.md D3).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoClaimView {
    /// The Agent family (`agents.kind.*` has its display name).
    agent_kind: String,
    lease_until_ms: u64,
}

/// Who wrote on a thread, as the window labels it. A conversation id stays on this Mac.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TodoActorView {
    Human,
    #[serde(rename_all = "camelCase")]
    Agent {
        agent_kind: String,
    },
}

impl From<&crate::todos::Actor> for TodoActorView {
    fn from(actor: &crate::todos::Actor) -> Self {
        match actor {
            crate::todos::Actor::Human => Self::Human,
            crate::todos::Actor::Agent { agent_kind, .. } => Self::Agent {
                agent_kind: agent_kind.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoNoteFileView {
    /// The attachment's id on the todo (`attachments` has the file itself).
    id: String,
    name: String,
    size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoOptionView {
    text: String,
    recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoAnswerView {
    at_ms: u64,
    by: TodoActorView,
    selected: Vec<String>,
    text: Option<String>,
}

/// One entry of a todo's thread (docs/specs/todo-collaboration.md D4-D6). Items of a kind this build
/// does not know are left out: they stay in the file untouched and show up on the build that knows them.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TodoThreadItemView {
    #[serde(rename_all = "camelCase")]
    Note {
        id: String,
        at_ms: u64,
        by: TodoActorView,
        text: String,
        files: Vec<TodoNoteFileView>,
    },
    #[serde(rename_all = "camelCase")]
    Question {
        id: String,
        at_ms: u64,
        by: TodoActorView,
        question: String,
        options: Vec<TodoOptionView>,
        answer: Option<TodoAnswerView>,
    },
}

impl TodoThreadItemView {
    fn from_item(item: &crate::todos::ThreadItem) -> Option<Self> {
        match &item.body {
            crate::todos::ThreadBody::Note(note) => Some(Self::Note {
                id: item.id.clone(),
                at_ms: item.at_ms,
                by: TodoActorView::from(&item.by),
                text: note.text.clone(),
                files: note
                    .files
                    .iter()
                    .map(|file| TodoNoteFileView {
                        id: file.id.clone(),
                        name: file.name.clone(),
                        size: file.size,
                    })
                    .collect(),
            }),
            crate::todos::ThreadBody::Question(asked) => Some(Self::Question {
                id: item.id.clone(),
                at_ms: item.at_ms,
                by: TodoActorView::from(&item.by),
                question: asked.question.clone(),
                options: asked
                    .options
                    .iter()
                    .map(|option| TodoOptionView {
                        text: option.text.clone(),
                        recommended: option.recommended,
                    })
                    .collect(),
                answer: asked.answer.as_ref().map(|answer| TodoAnswerView {
                    at_ms: answer.at_ms,
                    by: TodoActorView::from(&answer.by),
                    selected: answer.selected.clone(),
                    text: answer.text.clone(),
                }),
            }),
            crate::todos::ThreadBody::Unknown(_) => None,
        }
    }
}

/// What a todo waits for the person to answer (the oldest question without an answer).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoWaitingView {
    item_id: String,
    asked_at_ms: u64,
    question: String,
    /// Questions still open, this one included.
    open: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoEntryView {
    id: String,
    text: String,
    created_at_ms: u64,
    agent_kind: Option<String>,
    attachments: Vec<TodoAttachmentView>,
    /// Set while an Agent holds the todo and its lease has not run out.
    claim: Option<TodoClaimView>,
    /// Marked as a reminder for the person: no Agent claims or completes it.
    reminder_only: bool,
    /// What Agents and the person wrote on the todo, oldest first.
    thread: Vec<TodoThreadItemView>,
    /// Set while a question on the thread waits for the person's answer.
    waiting: Option<TodoWaitingView>,
}

impl From<crate::todos::TodoEntry> for TodoEntryView {
    fn from(entry: crate::todos::TodoEntry) -> Self {
        let claim = entry
            .live_claim(crate::todos::now_ms())
            .and_then(|claim| match &claim.by {
                crate::todos::Actor::Agent { agent_kind, .. } => Some(TodoClaimView {
                    agent_kind: agent_kind.clone(),
                    lease_until_ms: claim.lease_until_ms,
                }),
                crate::todos::Actor::Human => None,
            });
        let thread = entry
            .thread
            .iter()
            .filter_map(TodoThreadItemView::from_item)
            .collect();
        let waiting = entry.waiting().map(|waiting| TodoWaitingView {
            item_id: waiting.item_id,
            asked_at_ms: waiting.asked_at_ms,
            question: waiting.question,
            open: waiting.open,
        });
        Self {
            id: entry.id,
            text: entry.text,
            created_at_ms: entry.created_at_ms,
            agent_kind: entry.agent_kind,
            attachments: entry
                .attachments
                .iter()
                .map(TodoAttachmentView::from)
                .collect(),
            claim,
            reminder_only: entry.reminder_only,
            thread,
            waiting,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoneTodoEntryView {
    id: String,
    text: String,
    created_at_ms: u64,
    agent_kind: Option<String>,
    done_at_ms: u64,
    attachments: Vec<TodoAttachmentView>,
    /// The Agent family that completed it, when an Agent did.
    done_by: Option<String>,
    /// How it left the queue; absent in history recorded before this was kept.
    done_how: Option<crate::todos::DoneHow>,
    /// What was written on it before it was done, oldest first.
    thread: Vec<TodoThreadItemView>,
}

impl From<crate::todos::DoneTodoEntry> for DoneTodoEntryView {
    fn from(entry: crate::todos::DoneTodoEntry) -> Self {
        let done_by = match &entry.done_by {
            Some(crate::todos::Actor::Agent { agent_kind, .. }) => Some(agent_kind.clone()),
            _ => None,
        };
        Self {
            id: entry.id,
            text: entry.text,
            created_at_ms: entry.created_at_ms,
            agent_kind: entry.agent_kind,
            done_at_ms: entry.done_at_ms,
            done_by,
            done_how: entry.done_how,
            attachments: entry
                .attachments
                .iter()
                .map(TodoAttachmentView::from)
                .collect(),
            thread: entry
                .thread
                .iter()
                .filter_map(TodoThreadItemView::from_item)
                .collect(),
        }
    }
}

/// How a todo that a message refers to looks now (the chip standing for it), and where it sits.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoRefStateView {
    id: String,
    state: crate::todos::RefState,
    /// The project directory it sits under on this Mac; empty when it is not here.
    project: String,
}

/// References one message may ask about at once; a message holds far fewer.
const MAX_REF_STATES: usize = 200;

/// The state of each todo a message refers to, found by id alone. An id that names nothing here (a
/// todo that was deleted, or one that has not synced to this Mac) comes back as `gone`.
#[tauri::command]
pub async fn todos_ref_states(ids: Vec<String>) -> Vec<TodoRefStateView> {
    tauri::async_runtime::spawn_blocking(move || {
        let file = crate::todos::snapshot();
        let now_ms = crate::todos::now_ms();
        let mut seen = std::collections::HashSet::new();
        ids.into_iter()
            .filter(|id| seen.insert(id.clone()))
            .take(MAX_REF_STATES)
            .map(|id| match file.locate(&id) {
                Some(found) => TodoRefStateView {
                    state: found.state(now_ms),
                    project: found.project().to_string(),
                    id,
                },
                None => TodoRefStateView {
                    id,
                    state: crate::todos::RefState::Gone,
                    project: String::new(),
                },
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Resolve inline `agent-ref` keys (`<kind>:<id_or_prefix>`) for local or paired remote Mac sessions
/// (`docs/specs/agent-refs.md`). Queries the running daemon first (so live `waiting` state and remote
/// Mac snapshots are included) and falls back to local disk stores when the daemon is not running.
#[tauri::command]
pub async fn agent_ref_states(
    ids: Vec<String>,
    host_id: Option<String>,
) -> Vec<crate::agent_refs::AgentRefStateView> {
    let mut seen = std::collections::HashSet::new();
    let deduped: Vec<String> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .take(MAX_REF_STATES)
        .collect();
    if deduped.is_empty() {
        return Vec::new();
    }
    let normalized_host = host_id
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("local"))
        .map(str::to_owned);
    if let Some(value) =
        crate::client::session_edit_if_running(crate::agents::session_edit::Op::ResolveAgentRefs {
            ids: deduped.clone(),
            host_id: normalized_host.clone(),
        })
        .await
    {
        if let Ok(resolved) =
            serde_json::from_value::<Vec<crate::agent_refs::AgentRefStateView>>(value)
        {
            return resolved;
        }
    }
    if normalized_host.is_some() {
        let empty = crate::agent_refs::ResolutionIndex::default();
        return deduped.iter().map(|id| empty.resolve_raw(id)).collect();
    }
    tauri::async_runtime::spawn_blocking(move || {
        let index = crate::agent_refs::ResolutionIndex::load_local_from_disk();
        deduped.iter().map(|id| index.resolve_raw(id)).collect()
    })
    .await
    .unwrap_or_default()
}

/// One-shot list of sessions on `"local"` or a paired remote Mac for Popup `@` mention.
#[tauri::command]
pub async fn agent_mention_list(
    host_id: Option<String>,
) -> Vec<crate::agent_refs::AgentMentionItem> {
    let normalized_host = host_id
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("local"))
        .map(str::to_owned);
    if let Some(value) =
        crate::client::session_edit_if_running(crate::agents::session_edit::Op::AgentMentionList {
            host_id: normalized_host.clone(),
        })
        .await
    {
        if let Ok(items) = serde_json::from_value::<Vec<crate::agent_refs::AgentMentionItem>>(value)
        {
            return items;
        }
    }
    if normalized_host.is_some() {
        return Vec::new();
    }
    tauri::async_runtime::spawn_blocking(|| {
        let records = crate::agents::registry::AgentRegistry::read_persisted_records();
        let explicit = crate::agents::session_titles::entries_snapshot();
        let history = crate::history::own_session_summaries();
        crate::agent_refs::ResolutionIndex::from_local(
            &records,
            &std::collections::HashSet::new(),
            &explicit,
            &history,
        )
        .mention_items()
    })
    .await
    .unwrap_or_default()
}

/// The todo a reference opens: pending (the thread panel works on it) or finished (read only).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoRefView {
    project: String,
    pending: Option<TodoEntryView>,
    done: Option<DoneTodoEntryView>,
    /// Characters one note, question or answer on the thread may hold: the panel limits its boxes to it.
    thread_text_max: usize,
}

/// The todo a reference names, found by id alone; `None` when it is not on this Mac. `project` is the
/// project of the message that names it: a todo that replicas hold under several projects is read from
/// that one, and the panel tells a todo of another project (`project` differs) from its own.
#[tauri::command]
pub async fn todos_get_ref(id: String, project: Option<String>) -> Option<TodoRefView> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::locate_near(&id, project.as_deref()).map(|found| match found {
            crate::todos::Located::Pending { project, entry } => TodoRefView {
                project,
                pending: Some(TodoEntryView::from(entry)),
                done: None,
                thread_text_max: crate::todos::MAX_TEXT_CHARS,
            },
            crate::todos::Located::Done { project, entry } => TodoRefView {
                project,
                pending: None,
                done: Some(DoneTodoEntryView::from(entry)),
                thread_text_max: crate::todos::MAX_TEXT_CHARS,
            },
        })
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
pub async fn todos_list(project: String) -> Vec<TodoEntryView> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::list(&project)
            .into_iter()
            .map(TodoEntryView::from)
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn todos_add(
    project: String,
    text: String,
    file_paths: Option<Vec<String>>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
) -> Result<TodoEntryView, String> {
    let mut file_paths = file_paths.unwrap_or_default();
    let pasted_images = pasted_images.unwrap_or_default();
    validate_pasted_images(&pasted_images)?;
    if file_paths.len().saturating_add(pasted_images.len())
        > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
    {
        return Err(format!(
            "a todo can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }
    let pasted_images = normalize_pasted_image_filenames(pasted_images);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    tauri::async_runtime::spawn_blocking(move || {
        let paste_id = format!("todo-paste-{}", uuid::Uuid::new_v4());
        let paste_root = crate::paths::request_temp_dir(&paste_id);
        let result = (|| {
            file_paths.extend(save_pasted_images(&pasted_images, &paste_id)?);
            crate::todos::add_with_attachments(&project, &text, None, &file_paths, &cwd)
                .map(TodoEntryView::from)
                .map_err(|error| match error {
                    crate::todos::AddError::EmptyInput => "todo text must not be empty".to_string(),
                    crate::todos::AddError::Persist => "failed to save todo".to_string(),
                    crate::todos::AddError::Attachment(issue) => issue.to_string(),
                })
        })();
        let _ = std::fs::remove_dir_all(paste_root);
        result
    })
    .await
    .map_err(|error| format!("todo add task failed: {error}"))?
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn todos_update(
    project: String,
    id: String,
    expected_text: String,
    expected_attachment_ids: Vec<String>,
    text: String,
    keep_attachment_ids: Vec<String>,
    add_paths: Vec<String>,
) -> Result<TodoEntryView, String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::update_with_attachments(
            &project,
            &id,
            &expected_text,
            &expected_attachment_ids,
            &text,
            &keep_attachment_ids,
            &add_paths,
            &cwd,
        )
        .map(TodoEntryView::from)
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("todo update task failed: {error}"))?
}

/// Add or remove attachments without entering text-edit mode.
#[tauri::command]
pub async fn todos_update_attachments(
    project: String,
    id: String,
    add_paths: Vec<String>,
    remove_attachment_ids: Vec<String>,
) -> Result<TodoEntryView, String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::update_attachment_ids(&project, &id, &add_paths, &remove_attachment_ids, &cwd)
            .map(TodoEntryView::from)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("todo attachment update task failed: {error}"))?
}

/// Give clipboard images stable unique names before writing them into one temporary directory.
fn normalize_pasted_image_filenames(
    images: Vec<crate::models::ImageAttachment>,
) -> Vec<crate::models::ImageAttachment> {
    images
        .into_iter()
        .enumerate()
        .map(|(index, mut image)| {
            image.filename = image.filename.as_deref().and_then(|name| {
                let basename = name.rsplit(['/', '\\']).next()?.trim();
                (!basename.is_empty()).then(|| format!("{}-{basename}", index + 1))
            });
            image
        })
        .collect()
}

fn validate_pasted_images(images: &[crate::models::ImageAttachment]) -> Result<(), String> {
    const DATA_URL_OVERHEAD_BYTES: usize = 1024;
    const MAX_ENCODED_IMAGE_BYTES: usize =
        (crate::todo_attachments::MANAGED_MAX_BYTES as usize).div_ceil(3) * 4
            + DATA_URL_OVERHEAD_BYTES;

    if images.len() > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO {
        return Err(format!(
            "a todo can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }
    if images.iter().any(|image| {
        !image.media_type.starts_with("image/") || image.data.len() > MAX_ENCODED_IMAGE_BYTES
    }) {
        return Err(format!(
            "a pasted image must be at most {} bytes",
            crate::todo_attachments::MANAGED_MAX_BYTES
        ));
    }
    Ok(())
}

fn save_pasted_images(
    images: &[crate::models::ImageAttachment],
    paste_id: &str,
) -> Result<Vec<String>, String> {
    let paths = crate::cli::image_writer::save(images, paste_id, 0, crate::i18n::Lang::current())
        .map_err(|error| error.to_string())?;
    for path in &paths {
        let size = std::fs::metadata(path)
            .map_err(|error| format!("failed to inspect pasted image: {error}"))?
            .len();
        if size > crate::todo_attachments::MANAGED_MAX_BYTES {
            return Err(format!(
                "a pasted image must be at most {} bytes",
                crate::todo_attachments::MANAGED_MAX_BYTES
            ));
        }
    }
    Ok(paths)
}

/// Persist clipboard images into the selected todo. Clipboard blobs have no stable source path,
/// so they must fit the managed-file limit rather than degrading to a temporary path reference.
#[tauri::command]
pub async fn todos_attach_pasted_images(
    project: String,
    id: String,
    images: Vec<crate::models::ImageAttachment>,
) -> Result<TodoEntryView, String> {
    if images.is_empty() {
        return Err("no clipboard images supplied".to_string());
    }
    validate_pasted_images(&images)?;
    let images = normalize_pasted_image_filenames(images);

    tauri::async_runtime::spawn_blocking(move || {
        let paste_id = format!("todo-paste-{}", uuid::Uuid::new_v4());
        let paste_root = crate::paths::request_temp_dir(&paste_id);
        let result = (|| {
            let paths = save_pasted_images(&images, &paste_id)?;
            crate::todos::update_attachment_ids(
                &project,
                &id,
                &paths,
                &[],
                &std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            )
            .map(TodoEntryView::from)
            .map_err(|error| error.to_string())
        })();
        let _ = std::fs::remove_dir_all(paste_root);
        result
    })
    .await
    .map_err(|error| format!("todo clipboard image task failed: {error}"))?
}

#[tauri::command]
pub async fn todo_attachment_thumbnail(
    project: String,
    todo_id: String,
    attachment_id: String,
) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pending = crate::todos::list(&project)
            .into_iter()
            .find(|entry| entry.id == todo_id)
            .map(|entry| entry.attachments);
        let attachments = pending.or_else(|| {
            crate::todos::history(&project)
                .into_iter()
                .find(|entry| entry.id == todo_id)
                .map(|entry| entry.attachments)
        })?;
        let attachment = attachments
            .iter()
            .find(|attachment| attachment.id == attachment_id)?;
        crate::todo_attachments::read_thumbnail_data_url(&todo_id, attachment)
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
pub async fn todos_remove(project: String, id: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::remove_checked(&project, &id).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The window's "release" on a todo an Agent claimed: it goes back to the queue for anyone to take.
/// Returns whether there was a live claim to let go.
#[tauri::command]
pub async fn todos_release_claim(project: String, id: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match crate::todos::release_by_person(&project, &id) {
            Ok(crate::todos::Released::Released(_)) => Ok(true),
            Ok(crate::todos::Released::NotClaimed) | Err(crate::todos::ReleaseError::NotFound) => {
                Ok(false)
            }
            Err(error) => Err(format!("{error:?}")),
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The window's "reminder only" switch: while it is on, no Agent claims or completes the todo.
/// Returns whether anything changed.
#[tauri::command]
pub async fn todos_set_reminder_only(
    project: String,
    id: String,
    reminder_only: bool,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match crate::todos::set_reminder_only(&project, &id, reminder_only) {
            Ok(changed) => Ok(changed),
            Err(crate::todos::ReminderError::NotFound) => Ok(false),
            Err(error) => Err(format!("{error:?}")),
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// A person writes on a todo's thread, with files attached to the todo (the window's composer).
/// Returns the todo as it is afterwards.
#[tauri::command]
pub async fn todos_note(
    project: String,
    id: String,
    text: String,
    mut add_paths: Vec<String>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
) -> Result<TodoEntryView, String> {
    let pasted_images = pasted_images.unwrap_or_default();
    if !pasted_images.is_empty() {
        validate_pasted_images(&pasted_images)?;
    }
    if add_paths.len().saturating_add(pasted_images.len())
        > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
    {
        return Err(format!(
            "a todo can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }
    let pasted_images = normalize_pasted_image_filenames(pasted_images);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    tauri::async_runtime::spawn_blocking(move || {
        let paste_root = if pasted_images.is_empty() {
            None
        } else {
            let paste_id = format!("todo-note-paste-{}", uuid::Uuid::new_v4());
            let root = crate::paths::request_temp_dir(&paste_id);
            match save_pasted_images(&pasted_images, &paste_id) {
                Ok(paths) => {
                    add_paths.extend(paths);
                    Some(root)
                }
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&root);
                    return Err(error);
                }
            }
        };
        let result = crate::todos::write_note(&project, &id, &text, &add_paths, &cwd)
            .map(|appended| TodoEntryView::from(appended.entry))
            .map_err(|error| error.to_string());
        if let Some(root) = paste_root {
            let _ = std::fs::remove_dir_all(root);
        }
        result
    })
    .await
    .map_err(|error| format!("todo note task failed: {error}"))?
}

/// A person answers a question on a todo's thread: the options they picked and/or their own words.
/// Whoever answers first wins (the popup, the phone and IM answer the same questions).
#[tauri::command]
pub async fn todos_answer(
    project: String,
    id: String,
    item_id: String,
    selected: Vec<String>,
    text: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::answer(
            &project,
            &id,
            &item_id,
            &crate::todos::Reply { selected, text },
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("todo answer task failed: {error}"))?
}

/// A person takes an item off a thread: a question that no longer matters, or a note that should not
/// be there. An open question leaves with it, so the todo stops waiting.
#[tauri::command]
pub async fn todos_thread_remove(
    project: String,
    id: String,
    item_id: String,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match crate::todos::remove_item(&project, &id, &item_id) {
            Ok(_) => Ok(true),
            Err(crate::todos::ThreadError::NotFound | crate::todos::ThreadError::ItemNotFound) => {
                Ok(false)
            }
            Err(error) => Err(error.to_string()),
        }
    })
    .await
    .map_err(|error| format!("todo thread task failed: {error}"))?
}

/// GUI checkbox complete: dequeue into execution history (same path as whats-next `take`), recorded
/// as ticked off by a person. Returns whether the entry existed and was moved.
#[tauri::command]
pub async fn todos_complete(project: String, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        !crate::todos::take_as(&project, &[id], &crate::todos::Completion::checked()).is_empty()
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
pub async fn todos_clear(project: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::clear_checked(&project).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 拖拽排序（GUI 待办窗口，第 14 轮定案）：按给定 id 顺序重排；并发增删 best-effort。
#[tauri::command]
pub async fn todos_reorder(project: String, ids: Vec<String>) -> bool {
    tauri::async_runtime::spawn_blocking(move || crate::todos::reorder(&project, &ids))
        .await
        .unwrap_or(false)
}

/// 执行历史（第 16 轮定案）：最新在前。
#[tauri::command]
pub async fn todos_history(project: String) -> Vec<DoneTodoEntryView> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::history(&project)
            .into_iter()
            .map(DoneTodoEntryView::from)
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// 从历史一键恢复回待办队列末尾。
#[tauri::command]
pub async fn todos_restore(project: String, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || crate::todos::restore(&project, &id))
        .await
        .unwrap_or(false)
}

/// 清空本项目的执行历史（第 18 轮定案）。
#[tauri::command]
pub async fn todos_history_clear(project: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::todos::clear_history_checked(&project).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 待办窗口初始化负载：主题 + 语言（与 `agents_init` 同模式）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodosInit {
    theme: String,
    lang: String,
    /// 与弹窗一致的提交快捷键：`cmdEnter`（⌘/Ctrl+Enter）或 `enter`（裸 Enter）。
    popup_submit_key: String,
    /// Whether this computer can start a task for a local todo.
    new_task_supported: bool,
    /// Perf instrumentation is on for this process (`ASKHUMAN_PERF_ID` present); the frontend
    /// reports its milestones only then.
    perf: bool,
    /// The user's home directory, so the project header can abbreviate paths to `~/...`.
    home: String,
    /// Characters one note, question or answer on a thread can hold.
    thread_text_max: usize,
}

#[tauri::command]
pub async fn todos_init() -> TodosInit {
    tauri::async_runtime::spawn_blocking(|| {
        // iCloud todo sync: opening the window pulls if the last pull is stale; the file watcher
        // refreshes the lists when the result lands. Nothing waits for it.
        if crate::todo_sync::service::is_enabled() {
            std::thread::spawn(crate::todo_sync::service::refresh_if_stale);
        }
        // Read config on demand because GUI Host is long-lived and settings can change while idle.
        let config = AppConfig::load_without_secrets();
        TodosInit {
            theme: theme_str(config.general.theme),
            lang: crate::i18n::Lang::resolve(&config.general.language)
                .code()
                .to_string(),
            popup_submit_key: config.general.popup_submit_key.as_str().to_string(),
            new_task_supported: crate::integrations::agent_start::has_launcher(
                config.agent_tasks.terminal,
            ),
            perf: !crate::perf::effective_id().is_empty(),
            home: crate::paths::home().to_string_lossy().to_string(),
            thread_text_max: crate::todos::MAX_TEXT_CHARS,
        }
    })
    .await
    .unwrap_or_else(|_| TodosInit {
        theme: "auto".to_string(),
        lang: "en".to_string(),
        popup_submit_key: "cmdEnter".to_string(),
        new_task_supported: false,
        perf: false,
        home: String::new(),
        thread_text_max: crate::todos::MAX_TEXT_CHARS,
    })
}

/// One project's pending todos in the sidebar's "All todos" view.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoGroupView {
    /// Project key.
    key: String,
    entries: Vec<TodoEntryView>,
}

/// Groups with at least one pending todo, in key order (the frontend orders them like the
/// sidebar, which knows about activity and recency).
fn pending_groups(
    all: std::collections::HashMap<String, Vec<crate::todos::TodoEntry>>,
) -> Vec<TodoGroupView> {
    let mut groups: Vec<TodoGroupView> = all
        .into_iter()
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(key, entries)| TodoGroupView {
            key,
            entries: entries.into_iter().map(TodoEntryView::from).collect(),
        })
        .collect();
    groups.sort_by(|a, b| a.key.cmp(&b.key));
    groups
}

/// Pending todos of every project in a single read: the "All todos" view of the todos window.
/// Local file only, like `todos_list`; called on demand when that view is opened.
#[tauri::command]
pub async fn todos_all_pending() -> Vec<TodoGroupView> {
    tauri::async_runtime::spawn_blocking(|| pending_groups(crate::todos::all()))
        .await
        .unwrap_or_default()
}

/// 待办窗口项目选择器候选（spec todo-whats-next D9）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoProjectInfo {
    /// 项目 key（git 根路径）。
    pub key: String,
    /// 显示名（basename）。
    pub name: String,
    /// 该项目当前待办条数。
    pub count: usize,
    /// Finished todos in the project's history.
    pub history: usize,
    /// `withTodos` for pending or finished todos, `recent` for workspace or live Agent projects without either.
    pub section: String,
}

/// How far back [`rank_todo_projects`] counts the todos written in a project to tell how much it is
/// used. A month is long enough that one more todo rarely moves a project past another, and short
/// enough that a project nobody writes to any more sinks within weeks.
const TODO_USAGE_WINDOW_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Intermediate candidate shared by the two GUI selector sections.
///
/// The projects without todos rank like the IM `/todo` project pick (working → idle → pinned →
/// last used), see [`gui_todo_project_sort`]. The projects with todos rank by how much they are
/// used, see [`gui_todo_usage_sort`].
struct GuiTodoProjectCandidate {
    key: String,
    pinned: bool,
    last_used_at: u64,
    has_workspace: bool,
    /// 0 = working, 1 = idle, 2 = no live Agent.
    activity_rank: u8,
    todo_count: usize,
    history: usize,
    /// Todos written in the project within [`TODO_USAGE_WINDOW_MS`], pending or finished.
    written_recently: usize,
}

/// How many distinct todos were written in `project` since `since_ms`, finished ones included. A
/// todo that was restored from the history and finished again has several records but is one todo.
fn written_since(file: &crate::todos::TodoFile, project: &str, since_ms: u64) -> usize {
    let pending = file
        .projects
        .get(project)
        .into_iter()
        .flatten()
        .map(|entry| (entry.id.as_str(), entry.created_at_ms));
    let finished = file
        .history
        .get(project)
        .into_iter()
        .flatten()
        .map(|entry| (entry.id.as_str(), entry.created_at_ms));
    let mut seen = std::collections::HashSet::new();
    pending
        .chain(finished)
        .filter(|&(id, created_at_ms)| created_at_ms >= since_ms && seen.insert(id))
        .count()
}

/// Order of the projects that have todos: the most used first, by how many todos were written in
/// them lately and then by how many they hold in all.
///
/// Nothing that changes while the person works takes part. Whether an Agent works in a project
/// flips with every turn and a workspace's last-used time moves with every session, so ranking by
/// them made the list jump around; a pinned workspace is a setting of the task launcher, which this
/// window neither shows nor changes. Only a tie falls back to the workspace: the directories of one
/// repository always tie, so the one this Mac has and used most recently comes first and stands for
/// the repository. The name decides what is still tied.
fn gui_todo_usage_sort(
    a: &GuiTodoProjectCandidate,
    b: &GuiTodoProjectCandidate,
) -> std::cmp::Ordering {
    b.written_recently
        .cmp(&a.written_recently)
        .then_with(|| (b.todo_count + b.history).cmp(&(a.todo_count + a.history)))
        .then_with(|| b.has_workspace.cmp(&a.has_workspace))
        .then_with(|| b.last_used_at.cmp(&a.last_used_at))
        .then_with(|| {
            crate::project::display_name(&a.key)
                .to_lowercase()
                .cmp(&crate::project::display_name(&b.key).to_lowercase())
        })
        .then_with(|| a.key.cmp(&b.key))
}

fn gui_todo_project_sort(
    a: &GuiTodoProjectCandidate,
    b: &GuiTodoProjectCandidate,
) -> std::cmp::Ordering {
    a.activity_rank
        .cmp(&b.activity_rank)
        .then_with(|| b.pinned.cmp(&a.pinned))
        .then_with(|| b.has_workspace.cmp(&a.has_workspace))
        .then_with(|| b.last_used_at.cmp(&a.last_used_at))
        .then_with(|| {
            crate::project::display_name(&a.key)
                .to_lowercase()
                .cmp(&crate::project::display_name(&b.key).to_lowercase())
        })
        .then_with(|| a.key.cmp(&b.key))
}

/// One project of the picker, in the window's order. The iOS channel lists the same projects
/// (`daemon/runtime/ios_todos.rs`), so both go through [`rank_todo_projects`].
pub(crate) struct RankedTodoProject {
    pub key: String,
    pub count: usize,
    pub history: usize,
    /// 0 = an Agent works in the project, 1 = an idle one, 2 = none.
    pub activity_rank: u8,
    /// `withTodos` or `recent`.
    pub section: &'static str,
}

fn build_todo_project_list(agents: Option<&serde_json::Value>) -> Vec<TodoProjectInfo> {
    let file = crate::todos::snapshot();
    let sync = crate::todo_sync::service::projects();
    rank_todo_projects(
        &file,
        crate::agents::workspaces::list(),
        agents,
        sync.iter()
            .flat_map(|project| project.keys.iter().chain(project.cloud_key.iter())),
        crate::todos::now_ms(),
    )
    .into_iter()
    .map(|project| TodoProjectInfo {
        name: crate::project::display_name(&project.key),
        count: project.count,
        history: project.history,
        key: project.key,
        section: project.section.into(),
    })
    .collect()
}

/// Rank projects with pending or finished todos first, most used first ([`gui_todo_usage_sort`],
/// `now_ms` is where the window of recent use ends), then other workspaces and live Agents.
/// A sync registry link also makes a history-only project eligible.
pub(crate) fn rank_todo_projects<'a>(
    file: &'a crate::todos::TodoFile,
    workspaces: Vec<crate::agents::workspaces::Workspace>,
    agents: Option<&serde_json::Value>,
    registry_keys: impl IntoIterator<Item = &'a String>,
    now_ms: u64,
) -> Vec<RankedTodoProject> {
    let mut by_key: std::collections::HashMap<String, GuiTodoProjectCandidate> =
        std::collections::HashMap::new();

    // 最近 workspace 索引（隐藏项不列）——本地文件，瞬时。
    for workspace in workspaces.into_iter().filter(|workspace| !workspace.hidden) {
        let key = crate::project::detect_from(std::path::Path::new(&workspace.path));
        if key.is_empty() {
            continue;
        }
        let entry = by_key
            .entry(key.clone())
            .or_insert_with(|| GuiTodoProjectCandidate {
                key,
                pinned: false,
                last_used_at: 0,
                has_workspace: true,
                activity_rank: 2,
                todo_count: 0,
                history: 0,
                written_recently: 0,
            });
        entry.pinned |= workspace.pinned;
        entry.last_used_at = entry.last_used_at.max(workspace.last_used_at);
        entry.has_workspace = true;
    }

    let pending_keys = file
        .projects
        .iter()
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(key, _)| key);
    for key in pending_keys.chain(registry_keys) {
        by_key
            .entry(key.clone())
            .or_insert_with(|| GuiTodoProjectCandidate {
                key: key.clone(),
                pinned: false,
                last_used_at: 0,
                has_workspace: false,
                activity_rank: 2,
                todo_count: 0,
                history: 0,
                written_recently: 0,
            });
    }

    if let Some(agents) = agents {
        for rec in agents.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let rank = match rec.get("state").and_then(|v| v.as_str()) {
                Some("working") => 0u8,
                Some("idle") => 1u8,
                _ => continue,
            };
            let Some(cwd) = rec
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|c| !c.is_empty())
            else {
                continue;
            };
            let key = crate::project::detect_from(std::path::Path::new(cwd));
            if key.is_empty() {
                continue;
            }
            let entry = by_key
                .entry(key.clone())
                .or_insert_with(|| GuiTodoProjectCandidate {
                    key,
                    pinned: false,
                    last_used_at: 0,
                    has_workspace: false,
                    activity_rank: rank,
                    todo_count: 0,
                    history: 0,
                    written_recently: 0,
                });
            entry.activity_rank = entry.activity_rank.min(rank);
        }
    }

    let since_ms = now_ms.saturating_sub(TODO_USAGE_WINDOW_MS);
    let mut with_todos: Vec<GuiTodoProjectCandidate> = Vec::new();
    let mut recent: Vec<GuiTodoProjectCandidate> = Vec::new();
    for mut candidate in by_key.into_values() {
        candidate.todo_count = file.projects.get(&candidate.key).map_or(0, Vec::len);
        candidate.history = file.history.get(&candidate.key).map_or(0, Vec::len);
        if candidate.todo_count > 0 || candidate.history > 0 {
            candidate.written_recently = written_since(file, &candidate.key, since_ms);
            with_todos.push(candidate);
        } else if candidate.has_workspace || candidate.activity_rank < 2 {
            recent.push(candidate);
        }
    }
    with_todos.sort_by(gui_todo_usage_sort);
    recent.sort_by(gui_todo_project_sort);

    let mut out = Vec::with_capacity(with_todos.len() + recent.len());
    for (section, candidates) in [("withTodos", with_todos), ("recent", recent)] {
        for candidate in candidates {
            out.push(RankedTodoProject {
                key: candidate.key,
                count: candidate.todo_count,
                history: candidate.history,
                activity_rank: candidate.activity_rank,
                section,
            });
        }
    }
    out
}

/// Project picker from the local todo file, workspace index and sync registry.
/// The daemon's Agent snapshot is added by `todos_projects_enriched`.
#[tauri::command]
pub async fn todos_projects() -> Vec<TodoProjectInfo> {
    tauri::async_runtime::spawn_blocking(|| build_todo_project_list(None))
        .await
        .unwrap_or_default()
}

/// 项目选择器候选（含活跃 agent）：在本地列表之上合并 daemon agent 快照。
/// 前端在首屏 `todos_projects` 之后后台调用，避免下拉打开前卡在 IPC。
#[tauri::command]
pub async fn todos_projects_enriched() -> Vec<TodoProjectInfo> {
    let agents = crate::client::agents_snapshot_if_running().await;
    tokio::task::spawn_blocking(move || build_todo_project_list(agents.as_ref()))
        .await
        .inspect_err(|e| eprintln!("[askhuman] todos_projects_enriched worker failed: {e}"))
        .unwrap_or_default()
}

/// 打开（或聚焦）项目待办窗口（spec todo-whats-next D9）：经统一宿主路由（全局单窗）。
/// `dir` 为预选项目定位目录（如 agent 的 cwd），后端映射到 git 根 key；None＝前端自选默认。
/// `keep`: neutral open from the persistent window's sidebar; `dir` and `todo` are ignored.
#[tauri::command]
pub fn open_todos(
    app: AppHandle,
    dir: Option<String>,
    todo: Option<String>,
    keep: Option<bool>,
) -> Result<(), String> {
    if keep.unwrap_or(false) {
        route_open_window_as_left(app, crate::gui_host::WindowKind::Todos);
        return Ok(());
    }
    route_open_window_as(
        app,
        crate::gui_host::WindowKind::Todos,
        false,
        move || {
            dir.filter(|d| !d.trim().is_empty())
                .map(|d| crate::project::detect_from(std::path::Path::new(&d)))
                .filter(|k| !k.is_empty())
        },
        None,
        todo,
        false,
    );
    Ok(())
}

/// 打开（或聚焦）「新建 Agent 任务」窗口（spec gui-agent-task-launch）：经统一宿主路由
/// （全局单窗）。`project` 为预选项目 key、`todo` 为预选待办 id（待办行入口传入；均可空）。
#[tauri::command]
pub fn open_new_task(
    app: AppHandle,
    project: Option<String>,
    todo: Option<String>,
) -> Result<(), String> {
    route_open_window(
        app,
        crate::gui_host::WindowKind::NewTask,
        false,
        project.filter(|p| !p.trim().is_empty()),
        None,
        todo.filter(|t| !t.trim().is_empty()),
    );
    Ok(())
}

#[tauri::command]
pub async fn open_target_window(target: crate::gui_host::TargetWindow) -> Result<(), String> {
    crate::gui_host::open_target(target)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_fork_task(app: AppHandle, session: String) -> Result<(), String> {
    let session = session.trim();
    if session.is_empty() {
        return Err("source session is required".into());
    }
    route_open_window(
        app,
        crate::gui_host::WindowKind::ForkTask,
        false,
        None,
        Some(crate::gui_host::InterjectTarget {
            session: session.to_string(),
            agent: None,
            cwd: None,
        }),
        None,
    );
    Ok(())
}

/// 前端提交的作答内容（按问题顺序，每题一项）。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupSubmission {
    #[serde(default)]
    answers: Vec<QuestionAnswer>,
    /// One-shot instruction from the quick-reply menu ("I'm away", "stop using AskHuman").
    #[serde(default)]
    directive: Option<crate::daemon::away::Directive>,
    /// Notes written on passages of the message; the daemon cleans them (spec `message-annotations`).
    #[serde(default)]
    annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images (spec
    /// `attachment-annotations`).
    #[serde(default)]
    attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
}

#[tauri::command]
pub async fn submit_popup(
    app: AppHandle,
    submission: PopupSubmission,
    request_id: Option<String>,
    wake: Option<bool>,
) -> Result<(), String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let id = request_id.ok_or("shared popup submission requires a request ID")?;
        return inbox
            .submit_completed(
                &id,
                crate::ipc::ClientMsg::Answer {
                    request_id: id.clone(),
                    action: crate::models::ChannelAction::Send,
                    answers: submission.answers,
                    directive: submission.directive,
                    annotations: submission.annotations,
                    attachment_annotations: submission.attachment_annotations,
                    wake: wake.unwrap_or_default(),
                },
                crate::app::popup_inbox::CompletionFeedback::Sent,
            )
            .await;
    }
    if let Some(bridge) = app.try_state::<crate::app::GuiBridge>() {
        return bridge
            .submit(crate::ipc::ClientMsg::Answer {
                request_id: bridge.request_id(),
                action: crate::models::ChannelAction::Send,
                answers: submission.answers,
                directive: submission.directive,
                annotations: submission.annotations,
                attachment_annotations: submission.attachment_annotations,
                wake: wake.unwrap_or_default(),
            })
            .await;
    }
    Ok(())
}

#[tauri::command]
pub async fn submit_confirm_action(
    app: AppHandle,
    choice_index: usize,
    comment: Option<String>,
    request_id: Option<String>,
) -> Result<(), String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let id = request_id.ok_or("shared confirmation requires a request ID")?;
        return inbox
            .submit_completed(
                &id,
                crate::ipc::ClientMsg::ConfirmAnswer {
                    request_id: id.clone(),
                    choice_index,
                    comment,
                },
                crate::app::popup_inbox::CompletionFeedback::Submitted,
            )
            .await;
    }
    let bridge = app
        .try_state::<crate::app::GuiBridge>()
        .ok_or_else(|| "confirmation popup requires a daemon bridge".to_string())?;
    bridge
        .submit(crate::ipc::ClientMsg::ConfirmAnswer {
            request_id: bridge.request_id(),
            choice_index,
            comment,
        })
        .await
}

#[tauri::command]
pub fn confirm_popup_ready(app: AppHandle, request_id: Option<String>) -> Result<(), String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let id = request_id.ok_or("shared confirmation requires a request ID")?;
        inbox.request(&id)?;
        return inbox.send(crate::ipc::ClientMsg::ConfirmReady { request_id: id });
    }
    let bridge = app
        .try_state::<crate::app::GuiBridge>()
        .ok_or_else(|| "confirmation popup requires a daemon bridge".to_string())?;
    bridge.send_confirm_ready();
    Ok(())
}

/// Turn global away mode off everywhere: the escalation banner's button, the quick-reply menu's
/// "end away mode" entry (docs/specs/special-replies.md D21) and the desktop capsule. It ends on
/// this Mac and on every other paired Mac that has it on, whichever Mac the question came from,
/// the way the phone's "End" does. A Mac that cannot be reached keeps its switch (the tray and the
/// capsule keep listing it), which is not an error here; only a Mac that failed to apply is.
#[tauri::command]
pub async fn away_end() -> Result<(), String> {
    let results = crate::client::target_away_op(
        crate::ipc::AwayScope::AllAway,
        crate::daemon::away::AwayOp::End,
    )
    .await?;
    match results.into_values().find_map(|result| match result {
        crate::ipc::AwayResult::Failed(reason) => Some(reason),
        _ => None,
    }) {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

#[tauri::command]
pub fn popup_remote_seen(app: AppHandle, request_id: String) -> Result<(), String> {
    app.try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .remote_seen(&request_id)
}

#[tauri::command]
pub fn popup_remote_dismiss(app: AppHandle, request_id: String) -> Result<(), String> {
    app.try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .remote_dismiss(&app, &request_id)
}

#[tauri::command]
pub fn popup_remote_retry_body(
    app: AppHandle,
    request_id: String,
    generation: u64,
) -> Result<(), String> {
    app.try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .remote_retry_body(&request_id, generation)
}

#[tauri::command]
pub async fn popup_remote_todos_get(
    app: AppHandle,
    request_id: String,
) -> Result<serde_json::Value, String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    inbox.remote_todos_get(&request_id).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn popup_remote_todo_op(
    app: AppHandle,
    request_id: String,
    op: String,
    todo_id: Option<String>,
    text: Option<String>,
    order: Option<Vec<String>>,
    client_msg_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let inbox = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    inbox
        .remote_todo_op(&request_id, op, todo_id, text, order, client_msg_id)
        .await
}

/// The key this Mac's Todos window shows the project of `origin` under, when todo sync joins it with a
/// project here: the same repository, checked out on this Mac or only present as the iCloud replica.
fn local_todo_project(origin: &crate::ipc::RemoteOrigin) -> Option<String> {
    let repo = origin.origin_repo.as_deref()?;
    let projects = crate::todo_sync::service::projects();
    crate::todo_sync::service::key_for_repo(&projects, repo).map(str::to_owned)
}

/// The key of this Mac's own todo project for the repository of a remote popup, or `None` when the origin
/// Mac named no repository or todo sync does not know it here. The popup offers its Todos shortcut on it.
#[tauri::command]
pub async fn popup_remote_todos_project(
    app: AppHandle,
    request_id: String,
) -> Result<Option<String>, String> {
    let origin = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?
        .remote_origin(&request_id)?;
    // Reads the sync sidecar from disk.
    tauri::async_runtime::spawn_blocking(move || local_todo_project(&origin))
        .await
        .map_err(|e| e.to_string())
}

/// Opens this Mac's Todos window on the project of a remote popup (see [`popup_remote_todos_project`]).
/// `false` when there is none, so the popup falls back to the todo list it shows itself.
#[tauri::command]
pub async fn popup_remote_todos_open(app: AppHandle, request_id: String) -> Result<bool, String> {
    let Some(key) = popup_remote_todos_project(app.clone(), request_id).await? else {
        return Ok(false);
    };
    route_open_window(
        app,
        crate::gui_host::WindowKind::Todos,
        false,
        Some(key),
        None,
        None,
    );
    Ok(true)
}

/// Any away-mode operation from a window (console banner and per-session menu, desktop capsule):
/// the daemon owns the state and answers with the picture afterwards.
#[tauri::command]
pub async fn away_apply(
    op: crate::daemon::away::AwayOp,
) -> Result<crate::daemon::away::AwaySnapshot, String> {
    crate::client::away_op(op).await
}

/// The away picture the GUI Host last heard of the daemon (no daemon round trip, never starts
/// it); empty outside a Host or while nothing is set.
#[tauri::command]
pub fn away_cached(app: AppHandle) -> crate::daemon::away::AwaySnapshot {
    app.try_state::<crate::app::gui_host::HostState>()
        .and_then(|state| state.data.lock().unwrap().away.clone())
        .unwrap_or_default()
}

/// What the away-mode capsule window shows, with the app's theme and language. The window asks once
/// when it opens; later changes arrive as `capsule-state` events.
#[tauri::command]
pub fn capsule_init(app: AppHandle) -> crate::app::away_capsule::CapsuleInit {
    crate::app::away_capsule::init(&app)
}

/// The capsule page reports the size it needs (capsule or expanded card); the window follows.
#[tauri::command]
pub fn capsule_resize(app: AppHandle, width: f64, height: f64) {
    crate::app::away_capsule::resize(&app, width, height);
}

/// "Keep away" on the welcome-back card.
#[tauri::command]
pub fn capsule_dismiss_welcome(app: AppHandle) {
    crate::app::away_capsule::dismiss_welcome(&app);
}

/// The card's "view" button: bring the waiting question's popup forward.
#[tauri::command]
pub fn capsule_focus_waiting(app: AppHandle) {
    crate::app::away_capsule::focus_waiting(&app);
}

#[tauri::command]
pub async fn cancel_popup(app: AppHandle, request_id: Option<String>) -> Result<(), String> {
    if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let id = request_id.ok_or("shared cancellation requires a request ID")?;
        let show = inbox.request(&id)?;
        if let Some(request) = show
            .remote_ref()
            .filter(|_| show.interaction.confirm().is_some())
        {
            let submission = crate::ios::wire::ConfirmDecide {
                client_msg_id: uuid::Uuid::new_v4().to_string(),
                request_id: request.origin_request_id.clone(),
                wire_index: None,
                dismiss: true,
                input: None,
            };
            return inbox
                .submit_completed(
                    &id,
                    crate::ipc::ClientMsg::DesktopV7(Box::new(
                        crate::ipc::DesktopOp::PopupConfirm {
                            request,
                            submission,
                        },
                    )),
                    crate::app::popup_inbox::CompletionFeedback::Cancelled,
                )
                .await;
        }
        let message = match show.interaction {
            InteractionRequest::Ask(_) => crate::ipc::ClientMsg::Answer {
                request_id: id.clone(),
                action: crate::models::ChannelAction::Cancel,
                answers: Vec::new(),
                directive: None,
                annotations: Vec::new(),
                attachment_annotations: Vec::new(),
                wake: false,
            },
            InteractionRequest::Confirm(request) => {
                let choice_index = request
                    .choices
                    .iter()
                    .position(|choice| choice.id == request.dismiss_action_id)
                    .ok_or("confirmation has no dismiss action")?;
                crate::ipc::ClientMsg::ConfirmAnswer {
                    request_id: id.clone(),
                    choice_index,
                    comment: None,
                }
            }
        };
        return inbox
            .submit_completed(
                &id,
                message,
                crate::app::popup_inbox::CompletionFeedback::Cancelled,
            )
            .await;
    }
    if let Some(bridge) = app.try_state::<crate::app::GuiBridge>() {
        bridge.send_cancel();
    }
    Ok(())
}

// ===== 文件附件：打开 / 预览 / 缩略图 =====

#[tauri::command]
pub async fn local_image_prepare(
    window: tauri::Webview,
    registry: tauri::State<'_, crate::local_image::Registry>,
    scope: String,
    path: String,
    request_id: Option<String>,
    project: Option<String>,
    thumbnail: Option<bool>,
) -> Result<crate::local_image::Prepared, String> {
    crate::app::attachment_owner::allow_local_files(
        tauri::Manager::app_handle(&window),
        window.label(),
        request_id.as_deref(),
    )?;
    crate::local_image::prepare_for_window(
        window,
        registry,
        scope,
        path,
        project,
        thumbnail.unwrap_or(false),
    )
    .await
}

/// 用系统默认程序打开文件（macOS open / Windows start / Linux xdg-open）。
#[tauri::command]
pub async fn open_path(
    window: tauri::Window,
    path: String,
    request_id: Option<String>,
) -> Result<(), String> {
    if !tauri::Url::parse(&path).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto")) {
        crate::app::attachment_owner::allow_local_files(
            window.app_handle(),
            window.label(),
            request_id.as_deref(),
        )?;
    }
    blocking_command(move || open_with_system(&path)).await
}

#[tauri::command]
pub async fn open_terminal_path(window: tauri::Window, path: String) -> Result<(), String> {
    crate::app::attachment_owner::allow_local_files(window.app_handle(), window.label(), None)?;
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err("directory unavailable".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        crate::project_info::open_terminal(std::path::Path::new(&trimmed))
    })
    .await
    .map_err(|e| e.to_string())?
}

// The preview commands below take an owner id (`request_id`: the Popup's active request, or
// `history:<entry id>` in the History window) and an index. The file always comes from
// `attachment_owner`, never from the frontend. Their names predate the History window.

/// Generate a fresh snapshot only for a Markdown attachment assigned to the owner.
#[tauri::command]
pub async fn popup_preview_open_browser(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<(), String> {
    let path = crate::app::attachment_owner::file(&window, &request_id, index, true)?.path;
    static OPENERS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    let permit = OPENERS
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| "browser preview is busy")?;
    let app = window.app_handle().clone();
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        crate::attachment_browser::snapshot(&path, || {
            app.asset_resolver()
                .get("attachment-mermaid.js".into())
                .map(|asset| asset.bytes)
                .ok_or_else(|| "missing Mermaid renderer".into())
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    let launch_path = snapshot.clone();
    #[cfg(target_os = "macos")]
    let result = {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let dispatch = window
            .app_handle()
            .clone()
            .run_on_main_thread(move || {
                let result = crate::app::attachment_owner::file(&window, &request_id, index, true)
                    .and_then(|_| crate::attachment_browser::open(&launch_path));
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string());
        match dispatch {
            Ok(()) => rx.await.map_err(|e| e.to_string()).and_then(|r| r),
            Err(e) => Err(e),
        }
    };
    #[cfg(not(target_os = "macos"))]
    let result = tauri::async_runtime::spawn_blocking(move || {
        crate::app::attachment_owner::file(&window, &request_id, index, true)?;
        crate::attachment_browser::open(&launch_path)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    if result.is_err() {
        if let Some(parent) = snapshot.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
    drop(permit);
    result
}

#[tauri::command]
pub async fn popup_preview_prepare(
    window: tauri::Window,
    request_id: String,
    open: bool,
    version: u64,
) -> Result<crate::app::popup_preview::Layout, String> {
    crate::app::attachment_owner::check_window(&window, &request_id)?;
    if crate::app::popup_preview::uses_inbox(&window) {
        return Ok(crate::app::popup_inbox_geometry::prepare(
            &window,
            crate::app::popup_inbox_geometry::Request {
                preview: Some(open),
                ..Default::default()
            },
        )
        .await?
        .preview_layout());
    }
    crate::app::popup_preview::wait_idle(&window).await?;
    let app = window.app_handle().clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let result = crate::app::attachment_owner::check_window(&window, &request_id)
            .and_then(|_| crate::app::popup_preview::prepare(&window, open, version));
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn popup_preview_layout(
    window: tauri::Window,
    request_id: String,
    open: bool,
    main_extent: Option<f64>,
    version: u64,
    finished: Option<bool>,
) -> Result<crate::app::popup_preview::Layout, String> {
    if main_extent.is_some() && !open {
        return Err("Preview resize is unavailable".into());
    }
    crate::app::attachment_owner::check_window(&window, &request_id)?;
    if crate::app::popup_preview::uses_inbox(&window) {
        if let Some(extent) = main_extent {
            return Ok(crate::app::popup_inbox_geometry::resize_preview(
                &window,
                &request_id,
                extent,
                finished.unwrap_or(true),
            )
            .await?
            .preview_layout());
        }
        return Ok(
            crate::app::popup_inbox_geometry::commit(&window, version, None, false)
                .await?
                .preview_layout(),
        );
    }
    crate::app::popup_preview::wait_idle(&window).await?;
    let app = window.app_handle().clone();
    let owner = window.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let result =
            crate::app::attachment_owner::check_window(&window, &request_id).and_then(|_| {
                crate::app::popup_preview::change(
                    &window,
                    open,
                    main_extent,
                    version,
                    finished.unwrap_or(true),
                )
            });
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    let initial = rx.await.map_err(|e| e.to_string())??;
    crate::app::popup_preview::wait_idle(&owner).await?;
    Ok(crate::app::popup_preview::published(&owner).unwrap_or(initial))
}

/// 预览附件：macOS 用原生 QLPreviewPanel 展示「全部附件」并定位到 `index`，
/// 面板内方向键即可在附件间切换（与 Finder 一致）；其它平台回退为「打开」当前项。
#[tauri::command]
pub fn preview_attachments(
    app: AppHandle,
    window: tauri::WebviewWindow,
    paths: Vec<String>,
    index: usize,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // 取【调用方窗口】NSWindow 指针（弹窗或历史窗口）：把预览控制者插入其响应链，
        // 方可经协议控制面板（方向键切换）。回退到 popup 以兼容历史调用方。
        let win_ptr = window
            .ns_window()
            .ok()
            .or_else(|| {
                app.get_webview_window("popup")
                    .and_then(|w| w.ns_window().ok())
            })
            .map(|p| p as usize)
            .unwrap_or(0);
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            crate::macos_quicklook::show(app2, win_ptr, &paths, index);
        });
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window);
        let path = paths.get(index).ok_or_else(|| {
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.invalidAttachmentIndex").to_string()
        })?;
        open_with_system(path)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "origin",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PopupSessionHistoryPage {
    Local {
        items: Vec<crate::history::HistoryEntry>,
        more: bool,
        history_enabled: bool,
    },
    Remote {
        items: Vec<crate::ios::wire::SessionExchange>,
        more: bool,
    },
}

/// Paginated earlier exchanges for the session of one Popup request (Ask, Note, or Confirm).
/// Local requests return full desktop `HistoryEntry` records; remote Mac requests forward through
/// the origin Mac's `history.session.get` wire protocol.
#[tauri::command]
pub async fn popup_session_history(
    window: tauri::Window,
    request_id: String,
    before_ms: i64,
    before_id: Option<String>,
    limit: Option<u32>,
) -> Result<PopupSessionHistoryPage, String> {
    let target = crate::app::popup_preview::assigned_session_target(&window, &request_id, false)?;
    let clamped = limit
        .unwrap_or(5)
        .clamp(1, crate::ios::wire::SESSION_HISTORY_PAGE_MAX as u32);
    if target.is_remote {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or("popup inbox is unavailable")?;
        let page = inbox
            .remote_session_history_get(&request_id, before_ms, before_id, clamped)
            .await?;
        return Ok(PopupSessionHistoryPage::Remote {
            items: page.items,
            more: page.more,
        });
    }
    let page = tauri::async_runtime::spawn_blocking(move || {
        let history_enabled = crate::config::AppConfig::load_without_secrets()
            .general
            .history_limit()
            > 0;
        if !history_enabled {
            return PopupSessionHistoryPage::Local {
                items: Vec::new(),
                more: false,
                history_enabled: false,
            };
        }
        let found = if let (Some(kind), Some(sid)) = (
            target
                .agent_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            target
                .agent_session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            crate::history::sends_for_session_before(
                kind,
                sid,
                before_ms,
                before_id.as_deref(),
                clamped as usize,
            )
        } else if let Some(mcp_id) = target
            .mcp_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if target.project.is_empty() {
                crate::history::SendsPage {
                    entries: Vec::new(),
                    more: false,
                }
            } else {
                crate::history::sends_for_mcp_instance_before(
                    mcp_id,
                    &target.project,
                    before_ms,
                    before_id.as_deref(),
                    clamped as usize,
                )
            }
        } else {
            crate::history::SendsPage {
                entries: Vec::new(),
                more: false,
            }
        };
        PopupSessionHistoryPage::Local {
            items: found.entries,
            more: found.more,
            history_enabled: true,
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(page)
}

/// Resolve a clicked Markdown file link inside a remote historical exchange against the origin
/// Mac's `inline_assets` metadata cached when that page was fetched.
#[tauri::command]
pub fn popup_remote_history_link(
    window: tauri::Window,
    request_id: String,
    exchange_id: String,
    path: String,
) -> Result<crate::app::linked_files::Linked, String> {
    if window.label() != crate::app::attachment_owner::POPUP {
        return Err("attachment preview is unavailable in this window".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or_else(|| "attachment preview is unavailable in this window".to_string())?;
    if !inbox.active(&request_id) {
        return Err("Popup request is not active".into());
    }
    inbox.resolve_remote_history_inline_link(&request_id, &exchange_id, &path)
}

/// Read only an attachment assigned to the owner, off the GUI thread.
#[tauri::command]
pub async fn popup_preview_read(
    window: tauri::Window,
    webview: tauri::Webview,
    request_id: String,
    index: usize,
    generation: u64,
) -> Result<crate::attachment_preview::Loaded, String> {
    let remote = crate::app::attachment_owner::is_remote(&window, &request_id);
    if remote {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or("popup inbox is unavailable")?;
        if !inbox.active(&request_id) {
            return Err("Popup request is not active".into());
        }
    }
    let epoch = window
        .app_handle()
        .state::<crate::attachment_preview::ReadGeneration>();
    epoch.invalidate(&request_id, generation);
    // Download remote attachments BEFORE acquiring a local reader permit so slow network
    // transfers never stall local attachment previews.
    let path = if remote {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or("popup inbox is unavailable")?;
        if !inbox.active(&request_id) {
            return Err("Popup request is not active".into());
        }
        if !epoch.current(&request_id, generation) {
            return Err("stale attachment read".into());
        }
        let wire_gen = inbox.begin_remote_preview_transfer(&request_id, generation);
        if !epoch.current(&request_id, generation) {
            inbox.cancel_remote_preview_wire(&request_id, wire_gen);
            return Err("stale attachment read".into());
        }
        let resolved = if let Some((req_id, asset_id)) =
            crate::app::attachment_owner::parse_popup_remote_history_owner(&request_id)
        {
            if index != 0 {
                inbox.cancel_remote_preview_wire(&request_id, wire_gen);
                return Err("invalid attachment index".into());
            }
            inbox
                .resolve_remote_history_preview_file(req_id, asset_id, wire_gen)
                .await
        } else {
            inbox
                .resolve_remote_preview_file(&request_id, index, wire_gen, None)
                .await
        };
        inbox.finish_remote_preview_transfer(&request_id, wire_gen);
        let file = match resolved {
            Ok(file) => file,
            Err(err) => {
                if let Some(reason) = crate::app::popup_remote::classify_remote_preview_error(&err)
                {
                    if inbox.active(&request_id) && epoch.current(&request_id, generation) {
                        return Ok(crate::attachment_preview::Loaded {
                            request_id,
                            index,
                            generation,
                            content: crate::attachment_preview::Content::Unavailable { reason },
                        });
                    }
                }
                return Err(err);
            }
        };
        if !inbox.active(&request_id) || !epoch.current(&request_id, generation) {
            inbox.cancel_remote_preview_wire(&request_id, wire_gen);
            return Err("stale attachment read".into());
        }
        // Materialize the persistent export path right when the remote bytes land so the
        // attachment pill and preview image become immediately draggable, even for files whose
        // preview content falls back to `unsupported`.
        if let Ok(ready) = inbox.materialize_cached_remote_owner(&request_id, index) {
            emit_remote_attachment_ready(&window, &request_id, index, &ready.export_path);
        }
        file.path
    } else {
        crate::app::attachment_owner::file(&window, &request_id, index, true)?.path
    };
    static READERS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    let permit = READERS
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    crate::app::attachment_owner::preview_file(&window, &request_id, index, true)?;
    if !epoch.current(&request_id, generation) {
        return Err("stale attachment read".into());
    }
    let read_path = path.clone();
    let owner = webview.label().to_owned();
    let registry = window
        .app_handle()
        .state::<crate::local_image::Registry>()
        .inner()
        .clone();
    let read_registry = if remote {
        registry.for_remote_request(crate::app::attachment_owner::underlying_request_id(
            &request_id,
        ))
    } else {
        registry.clone()
    };
    let read_owner = owner.clone();
    let content = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        crate::attachment_preview::load_url(&read_path, &read_registry, &read_owner)
    })
    .await
    .map_err(|e| e.to_string())?;
    let current = crate::app::attachment_owner::preview_file(&window, &request_id, index, true);
    if current.is_err()
        || !epoch.current(&request_id, generation)
        || window
            .app_handle()
            .get_webview_window(window.label())
            .is_none()
    {
        content.release_image(&registry, &owner);
        return Err(current
            .err()
            .unwrap_or_else(|| "stale attachment read".into()));
    }
    if matches!(content, crate::attachment_preview::Content::Native { .. }) {
        window
            .app_handle()
            .state::<crate::attachment_preview::NativePermits>()
            .allow(&request_id, index, &path);
    }
    Ok(crate::attachment_preview::Loaded {
        request_id,
        index,
        generation,
        content,
    })
}
/// Frame and attachment are validated independently; the frontend never supplies a file path.
#[tauri::command]
pub async fn popup_preview_native(
    window: tauri::Window,
    request_id: String,
    index: Option<usize>,
    version: u64,
    rect: Option<crate::attachment_preview::ViewRect>,
    bare_enter: bool,
    radius: Option<f64>,
) -> Result<(), String> {
    crate::app::attachment_owner::check_window(&window, &request_id)?;
    let app = window.app_handle();
    app.state::<crate::attachment_preview::NativeGeneration>()
        .0
        .invalidate(&request_id, version);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (index, rect, bare_enter, radius);
        Err("system preview is only available on macOS".into())
    }
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let window = window.clone();
        app.run_on_main_thread(move || {
            let result = (|| {
                crate::app::attachment_owner::check_window(&window, &request_id)?;
                if !window
                    .app_handle()
                    .state::<crate::attachment_preview::NativeGeneration>()
                    .0
                    .current(&request_id, version)
                {
                    return Err("stale system preview".into());
                }
                let layout = crate::app::popup_preview::published(&window);
                let native = index.zip(rect).filter(|_| {
                    layout
                        .as_ref()
                        .is_some_and(|l| l.side != crate::app::popup_preview_geometry::Side::Closed)
                });
                let Some((index, rect)) = native else {
                    return crate::macos_attachment_preview::update_view(
                        &window,
                        &request_id,
                        None,
                        None,
                        None,
                        bare_enter,
                    );
                };
                let file =
                    crate::app::attachment_owner::preview_file(&window, &request_id, index, true)?;
                if !window
                    .app_handle()
                    .state::<crate::attachment_preview::NativePermits>()
                    .check(&request_id, index, &file.path)
                {
                    return Err("attachment changed or is not a system preview".into());
                }
                let size = window.inner_size().map_err(|e| e.to_string())?;
                let scale = window.scale_factor().map_err(|e| e.to_string())?;
                let (main_edge, width, height) = if crate::app::popup_preview::uses_inbox(&window) {
                    crate::app::popup_inbox_geometry::preview_bounds(&window)
                        .ok_or("popup layout unavailable")?
                } else {
                    (
                        layout.unwrap().main_width,
                        size.width as f64 / scale,
                        size.height as f64 / scale,
                    )
                };
                let frame = rect
                    .clipped(main_edge, width, height)
                    .map(|rect| rect.framed(width, height, radius));
                if let Some(frame) = frame {
                    crate::macos_attachment_preview::update_view(
                        &window,
                        &request_id,
                        Some(index),
                        Some(&file.path),
                        Some(frame),
                        bare_enter,
                    )
                } else {
                    crate::macos_attachment_preview::update_view(
                        &window,
                        &request_id,
                        None,
                        None,
                        None,
                        bare_enter,
                    )
                }
            })();
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFindRequest {
    pub request_id: String,
    pub index: usize,
    pub generation: u64,
    pub action: String,
    pub query: String,
    pub case_sensitive: bool,
    pub navigate: bool,
    pub delta: isize,
}

/// Search shares the owner's bounded native-preview permit; no path comes from JS.
#[tauri::command]
pub async fn popup_preview_find(
    window: tauri::Window,
    search: PreviewFindRequest,
) -> Result<(), String> {
    crate::app::attachment_owner::check_window(&window, &search.request_id)?;
    if !matches!(search.action.as_str(), "search" | "cancel" | "go" | "focus")
        || search.query.len() > 16 * 1024
    {
        return Err("invalid preview search".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = search;
        Err("system preview search is only available on macOS".into())
    }
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let app = window.app_handle().clone();
        app.run_on_main_thread(move || {
            let result = (|| {
                let file = crate::app::attachment_owner::preview_file(
                    &window,
                    &search.request_id,
                    search.index,
                    true,
                )?;
                if !window
                    .app_handle()
                    .state::<crate::attachment_preview::NativePermits>()
                    .check(&search.request_id, search.index, &file.path)
                {
                    return Err("attachment changed or is not a system preview".into());
                }
                crate::macos_attachment_preview::find_in_view(&window, &search)
            })();
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
}

#[tauri::command]
pub fn popup_preview_cancel_read(
    window: tauri::Window,
    request_id: String,
    generation: u64,
) -> Result<(), String> {
    crate::app::attachment_owner::check_window(&window, &request_id)?;
    window
        .app_handle()
        .state::<crate::attachment_preview::ReadGeneration>()
        .invalidate(&request_id, generation);
    if crate::app::attachment_owner::is_remote(&window, &request_id) {
        if let Some(inbox) = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
        {
            inbox.cancel_remote_preview_transfer(&request_id, generation);
        }
    }
    Ok(())
}
#[tauri::command]
pub async fn popup_preview_thumbnail(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<Option<String>, String> {
    if crate::app::attachment_owner::is_remote(&window, &request_id) {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or("popup inbox is unavailable")?;
        if let Some((parent_id, asset_id)) =
            crate::app::attachment_owner::parse_popup_remote_history_owner(&request_id)
        {
            if index != 0 {
                return Err("invalid attachment index".into());
            }
            return inbox.remote_history_thumbnail(parent_id, asset_id).await;
        }
        return inbox.remote_thumbnail(&request_id, index).await;
    }
    let path = crate::app::attachment_owner::file(&window, &request_id, index, false)?.path;
    let image = crate::attachment_preview::thumbnail_async(path).await?;
    crate::app::attachment_owner::file(&window, &request_id, index, false)?;
    Ok(image)
}

#[tauri::command]
pub async fn popup_preview_reveal(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<(), String> {
    if crate::app::attachment_owner::is_remote(&window, &request_id) {
        return run_remote_attachment_reveal_saved(window, request_id, index).await;
    }
    let path = crate::app::attachment_owner::file(&window, &request_id, index, true)?.path;
    reveal_local_path(&window, path).await
}

async fn reveal_local_path(window: &tauri::Window, path: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .app_handle()
            .run_on_main_thread(move || {
                let _ = tx.send(crate::macos_menu::reveal_file(&path));
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        tauri::async_runtime::spawn_blocking(move || {
            crate::app::popup_preview_actions::reveal(&path)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

fn emit_remote_attachment_ready(
    window: &tauri::Window,
    request_id: &str,
    index: usize,
    export_path: &str,
) {
    let payload = if let Some((req_id, asset_id)) =
        crate::app::attachment_owner::parse_popup_remote_history_owner(request_id)
    {
        serde_json::json!({
            "requestId": request_id,
            "parentRequestId": req_id,
            "assetId": asset_id,
            "index": index,
            "exportPath": export_path,
        })
    } else {
        serde_json::json!({
            "requestId": request_id,
            "index": index,
            "exportPath": export_path,
        })
    };
    let _ = window.emit("popup-remote-attachment-ready", payload);
}

fn emit_remote_attachment_saved(
    window: &tauri::Window,
    request_id: &str,
    index: usize,
    saved: &crate::app::popup_remote::RemoteDownloadResult,
) {
    emit_remote_attachment_ready(window, request_id, index, &saved.export_path);
    let _ = window.emit(
        "popup-remote-attachment-saved",
        serde_json::json!({
            "requestId": request_id,
            "index": index,
            "path": saved.path,
            "fileName": saved.file_name,
            "exportPath": saved.export_path,
        }),
    );
}

#[tauri::command]
pub fn popup_remote_attachment_states(
    window: tauri::Window,
    request_id: String,
) -> Result<crate::app::popup_remote::RemoteAttachmentStates, String> {
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    inbox.remote_owner_states(&request_id)
}

fn active_remote_inbox<'a>(
    window: &'a tauri::Window,
    request_id: &str,
) -> Result<tauri::State<'a, crate::app::popup_inbox::Inbox>, String> {
    if !crate::app::attachment_owner::is_remote(window, request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.active(request_id) {
        return Err("Popup request is not active".into());
    }
    Ok(inbox)
}

#[tauri::command]
pub async fn popup_remote_document_image(
    window: tauri::Window,
    request_id: String,
    parent_index: usize,
    ref_key: String,
) -> Result<crate::app::popup_remote::RemoteDocumentImageResult, String> {
    active_remote_inbox(&window, &request_id)?
        .resolve_remote_document_image(&request_id, parent_index, &ref_key)
        .await
}

#[tauri::command]
pub async fn popup_remote_cached_image(
    window: tauri::Window,
    registry: tauri::State<'_, crate::local_image::Registry>,
    request_id: String,
    index: usize,
    thumbnail: Option<bool>,
) -> Result<Option<crate::local_image::Prepared>, String> {
    active_remote_inbox(&window, &request_id)?
        .remote_cached_image(
            registry.inner(),
            window.label(),
            &request_id,
            index,
            thumbnail.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn popup_remote_attachment_fetch(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteFetchResult, String> {
    let inbox = active_remote_inbox(&window, &request_id)?;
    let result = inbox.fetch_remote_owner_file(&request_id, index).await?;
    emit_remote_attachment_ready(&window, &request_id, index, &result.export_path);
    Ok(result)
}

pub(crate) async fn run_remote_attachment_download(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteDownloadResult, String> {
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.active(&request_id) {
        return Err("Popup request is not active".into());
    }
    let saved = inbox
        .download_remote_owner_to_downloads(&request_id, index)
        .await?;
    emit_remote_attachment_saved(&window, &request_id, index, &saved);
    Ok(saved)
}

#[tauri::command]
pub async fn popup_remote_attachment_download(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteDownloadResult, String> {
    run_remote_attachment_download(window, request_id, index).await
}

pub(crate) async fn run_remote_attachment_save_as(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<Option<crate::app::popup_remote::RemoteDownloadResult>, String> {
    use tauri_plugin_dialog::DialogExt;
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.active(&request_id) {
        return Err("Popup request is not active".into());
    }
    let meta = inbox.remote_owner_meta(&request_id, index)?;
    if meta.gone {
        return Err("remote attachment is no longer available".into());
    }
    if meta.too_large {
        return Err("remote attachment exceeds transfer limit".into());
    }
    let fallback_index =
        if crate::app::attachment_owner::parse_popup_remote_history_owner(&request_id).is_some() {
            0
        } else {
            index
        };
    let safe_name =
        crate::app::popup_remote::sanitized_preview_filename(&meta.name, fallback_index);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = window
        .app_handle()
        .dialog()
        .file()
        .set_file_name(&safe_name)
        .set_parent(&window);
    if let Some(dir) = crate::app::popup_remote::default_downloads_dir() {
        builder = builder.set_directory(dir);
    }
    builder.save_file(move |picked| {
        let _ = tx.send(picked);
    });
    let Some(picked) = rx.await.map_err(|_| "save dialog was closed".to_string())? else {
        return Ok(None);
    };
    let dest = picked
        .into_path()
        .map_err(|e| format!("invalid destination path: {e}"))?;
    let saved = inbox
        .save_remote_owner_to_path(&request_id, index, &dest)
        .await?;
    emit_remote_attachment_saved(&window, &request_id, index, &saved);
    Ok(Some(saved))
}

#[tauri::command]
pub async fn popup_remote_attachment_save_as(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<Option<crate::app::popup_remote::RemoteDownloadResult>, String> {
    run_remote_attachment_save_as(window, request_id, index).await
}

pub(crate) async fn run_remote_attachment_open(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteFetchResult, String> {
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.active(&request_id) {
        return Err("Popup request is not active".into());
    }
    let fetched = inbox.fetch_remote_owner_file(&request_id, index).await?;
    emit_remote_attachment_ready(&window, &request_id, index, &fetched.export_path);
    let open_target = fetched.export_path.clone();
    blocking_command(move || open_with_system(&open_target)).await?;
    Ok(fetched)
}

#[tauri::command]
pub async fn popup_remote_attachment_open(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteFetchResult, String> {
    run_remote_attachment_open(window, request_id, index).await
}

pub(crate) async fn run_remote_attachment_copy_file(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<crate::app::popup_remote::RemoteFetchResult, String> {
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    if !inbox.active(&request_id) {
        return Err("Popup request is not active".into());
    }
    let fetched = inbox.fetch_remote_owner_file(&request_id, index).await?;
    emit_remote_attachment_ready(&window, &request_id, index, &fetched.export_path);
    #[cfg(target_os = "macos")]
    {
        let path = fetched.export_path.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .app_handle()
            .run_on_main_thread(move || {
                let _ = tx.send(crate::macos_menu::copy_file_to_pasteboard(&path));
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())??;
    }
    Ok(fetched)
}

pub(crate) async fn run_remote_attachment_reveal_saved(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<(), String> {
    if !crate::app::attachment_owner::is_remote(&window, &request_id) {
        return Err("not a remote popup".into());
    }
    let inbox = window
        .app_handle()
        .try_state::<crate::app::popup_inbox::Inbox>()
        .ok_or("popup inbox is unavailable")?;
    let path = inbox
        .saved_remote_owner_path(&request_id, index)?
        .to_string_lossy()
        .into_owned();
    reveal_local_path(&window, path).await
}

#[tauri::command]
pub async fn popup_remote_attachment_reveal_saved(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<(), String> {
    run_remote_attachment_reveal_saved(window, request_id, index).await
}

#[tauri::command]
pub fn popup_preview_menu(
    window: tauri::Window,
    request_id: String,
    index: usize,
) -> Result<(), String> {
    if crate::app::attachment_owner::is_remote(&window, &request_id) {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or("popup inbox is unavailable")?;
        if !inbox.active(&request_id) {
            return Err("Popup request is not active".into());
        }
        let meta = inbox.remote_owner_meta(&request_id, index)?;
        let available = !meta.too_large && !meta.gone;
        let has_saved = inbox.has_saved_remote_owner_file(&request_id, index);
        let app = window.app_handle().clone();
        app.clone()
            .run_on_main_thread(move || {
                #[cfg(target_os = "macos")]
                crate::macos_menu::show_remote_attachment(
                    app, request_id, index, meta.name, available, has_saved,
                );
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = app;
                    let _ = crate::app::popup_preview_actions::remote_menu(
                        &window,
                        &request_id,
                        index,
                        &meta.name,
                        available,
                        has_saved,
                    );
                }
            })
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let path = crate::app::attachment_owner::file(&window, &request_id, index, true)?.path;
    let app = window.app_handle().clone();
    app.clone()
        .run_on_main_thread(move || {
            if crate::app::attachment_owner::file(&window, &request_id, index, true).is_err() {
                return;
            }
            #[cfg(target_os = "macos")]
            crate::macos_menu::show_attachment(app, path, request_id, index);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = path;
                let _ = crate::app::popup_preview_actions::menu(&window, &request_id, index);
            }
        })
        .map_err(|e| e.to_string())
}

/// Register a file that the owner's text (or a previewed Markdown file) links to, so the preview
/// commands can address it by index like an attachment. The one preview command that takes a path
/// from the frontend; the path is looked at and bounded here, and only a user gesture reaches it
/// (docs/specs/popup-file-links.md §4).
#[tauri::command]
pub async fn popup_preview_link(
    window: tauri::Window,
    request_id: String,
    path: String,
) -> Result<crate::app::linked_files::Linked, String> {
    use crate::app::linked_files::{resolve, Linked, Resolved};
    if crate::app::attachment_owner::is_remote(&window, &request_id) {
        let inbox = window
            .app_handle()
            .try_state::<crate::app::popup_inbox::Inbox>()
            .ok_or_else(|| "attachment preview is unavailable in this window".to_string())?;
        if !inbox.active(&request_id) {
            return Err("Popup request is not active".into());
        }
        if crate::app::attachment_owner::parse_popup_remote_history_owner(&request_id).is_some() {
            return Err("remote history link requires exchange context".into());
        }
        return inbox.resolve_remote_inline_link(&request_id, &path);
    }
    // Look at nothing on disk for an owner this window may not preview.
    crate::app::attachment_owner::files(&window, &request_id, true)?;
    let resolved = tauri::async_runtime::spawn_blocking(move || resolve(&path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(str::to_owned)?;
    match resolved {
        Resolved::Other => Ok(Linked::Other),
        Resolved::File(file) => {
            // The owner may have finished while the file was being looked at: register against
            // the owner as it is now.
            let index = crate::app::attachment_owner::link(&window, &request_id, file.clone())?;
            Ok(Linked::File { index, file })
        }
    }
}

/// Maximum image size accepted by `image_data_url` (32 MiB, matching `MAX_DRAFT_IMAGE_BYTES`).
const MAX_IMAGE_DATA_URL_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum paths probed in a single `attachments_exist` IPC call.
const MAX_ATTACHMENTS_EXIST_PATHS: usize = 256;

/// Returns true for UNC / SMB / device network paths (`\\server\share`, `//server/share`,
/// `/\server\share`, `\/server/share`, `\\?\UNC\...`, `\\?\GLOBALROOT\...`) so Windows never
/// initiates silent SMB / Net-NTLMv2 connections from untrusted paths. Only strict local verbatim
/// drive paths (`\\?\C:\...` or `\\?\C:/...`) are exempted.
pub(crate) fn is_unc_path(path: &str) -> bool {
    let bytes = path.trim().as_bytes();
    if bytes.len() < 2 || !matches!(bytes[0], b'/' | b'\\') || !matches!(bytes[1], b'/' | b'\\') {
        return false;
    }
    // Allow strictly local Windows verbatim drive paths (`\\?\C:\...` or `\\?\C:/...`).
    if bytes.len() >= 7
        && bytes[0] == b'\\'
        && bytes[1] == b'\\'
        && bytes[2] == b'?'
        && bytes[3] == b'\\'
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
        && matches!(bytes[6], b'\\' | b'/')
    {
        return false;
    }
    true
}

/// Read a bounded image file into a base64 data URL. Shared by `read_image_data_url` and the
/// popup's drop reader (`popup_drop::popup_drop_read_image`), which needs the `io::Error` to say why.
pub(crate) fn image_data_url(path: &str) -> std::io::Result<String> {
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine;
    use std::io::Read;

    if is_unc_path(path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "network UNC paths are not allowed",
        ));
    }
    let Some(mime) = image_mime_from_path_checked(path) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unsupported image file type",
        ));
    };
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_DATA_URL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_DATA_URL_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "image exceeds maximum size limit",
        ));
    }
    Ok(format!("data:{};base64,{}", mime, B64.encode(bytes)))
}

/// 读取本地图片并返回 base64 data URL（供前端缩略图显示）。
#[tauri::command]
pub async fn read_image_data_url(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        image_data_url(&path).map_err(|e| {
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.readFileFailed")
                .replace("{e}", &e.to_string())
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Whether each attachment's file is still there, in the order asked. Only a file the system says is not found counts as
/// gone: a path that cannot be examined for any other reason (a refused look at a protected folder, say) is not marked,
/// since a wrong "gone" costs the user a file they could still use.
#[tauri::command]
pub async fn attachments_exist(
    window: tauri::Window,
    paths: Vec<String>,
    request_id: Option<String>,
) -> Result<Vec<bool>, String> {
    crate::app::attachment_owner::allow_local_files(
        window.app_handle(),
        window.label(),
        request_id.as_deref(),
    )?;
    tauri::async_runtime::spawn_blocking(move || local_attachments_exist(paths))
        .await
        .map_err(|error| error.to_string())
}

fn local_attachments_exist(paths: Vec<String>) -> Vec<bool> {
    paths
        .iter()
        .enumerate()
        .map(|(idx, path)| {
            if idx >= MAX_ATTACHMENTS_EXIST_PATHS || is_unc_path(path) {
                return false;
            }
            match std::fs::metadata(path) {
                Ok(_) => true,
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
            }
        })
        .collect()
}

/// 获取文件的系统图标（macOS：NSWorkspace，Finder 同款）并返回 PNG data URL，
/// 供前端把 -f 附件胶囊拖出到其它应用时作为拖拽预览图标。
#[tauri::command]
pub async fn file_icon_data_url(
    window: tauri::Window,
    app: AppHandle,
    path: String,
    request_id: Option<String>,
) -> Result<String, String> {
    if let Err(err) =
        crate::app::attachment_owner::allow_local_files(&app, window.label(), request_id.as_deref())
    {
        let allowed_export = window.label() == crate::app::attachment_owner::POPUP
            && app
                .try_state::<crate::app::popup_inbox::Inbox>()
                .is_some_and(|inbox| inbox.is_exported_remote_path(&path));
        if !allowed_export {
            return Err(err);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(crate::macos_quicklook::file_icon_png_base64(&path));
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, path);
        Err(crate::i18n::tr(crate::i18n::Lang::current(), "cmd.fileIconUnsupported").to_string())
    }
}

/// 弹出 -f 附件胶囊的原生右键菜单（Finder 风格）。macOS 专属，其它平台为空操作。
#[tauri::command]
pub fn show_attachment_menu(app: AppHandle, path: String) {
    #[cfg(target_os = "macos")]
    {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            crate::macos_menu::show(app2, path);
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, path);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OpenTarget {
    Url(String),
    File(String),
    Reveal(String),
}

fn has_uri_scheme(value: &str) -> bool {
    let bytes = value.as_bytes();
    // Single-letter prefix like `C:\` or `C:/` is a Windows drive letter, not a URI scheme.
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    let Some(colon) = value.find(':') else {
        return false;
    };
    colon >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1..colon]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

pub(crate) fn is_executable_or_bundle_path(path: &str) -> bool {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let ext = std::path::Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if cfg!(target_os = "windows") && ext == "js" {
        return true;
    }
    matches!(
        ext.as_str(),
        "app"
            | "command"
            | "terminal"
            | "webloc"
            | "inetloc"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "csh"
            | "tcsh"
            | "ksh"
            | "dmg"
            | "pkg"
            | "mpkg"
            | "scpt"
            | "scptd"
            | "applescript"
            | "workflow"
            | "action"
            | "osax"
            | "jar"
            | "jnlp"
            | "exe"
            | "bat"
            | "cmd"
            | "com"
            | "msi"
            | "msp"
            | "ps1"
            | "psm1"
            | "psd1"
            | "vbs"
            | "vbe"
            | "jse"
            | "wsf"
            | "wsh"
            | "hta"
            | "scr"
            | "pif"
            | "cpl"
            | "lnk"
            | "url"
            | "reg"
            | "inf"
            | "appimage"
            | "desktop"
            | "run"
            | "bin"
    )
}

fn classify_open_target(raw: &str) -> Result<OpenTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("refused invalid path or URL".into());
    }
    if is_unc_path(trimmed) {
        return Err("refused network UNC path".into());
    }
    if has_uri_scheme(trimmed) {
        let parsed = reqwest::Url::parse(trimmed).map_err(|_| "invalid URL".to_string())?;
        return match parsed.scheme() {
            "http" | "https" | "mailto" => Ok(OpenTarget::Url(parsed.to_string())),
            _ => Err("unsupported URL scheme".into()),
        };
    }
    if trimmed.starts_with('-') {
        return Err("refused flag-like relative path".into());
    }
    if is_executable_or_bundle_path(trimmed) {
        Ok(OpenTarget::Reveal(trimmed.to_string()))
    } else {
        Ok(OpenTarget::File(trimmed.to_string()))
    }
}

#[cfg(target_os = "windows")]
fn shell_execute_open(target: &str) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{S_FALSE, S_OK};
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    struct ShellApartment;
    impl Drop for ShellApartment {
        fn drop(&mut self) {
            // SAFETY: Both successful initialization results require one same-thread release.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: The reserved pointer is null. Leave an incompatible existing apartment untouched.
    let status = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    let _apartment = match status {
        S_OK | S_FALSE => Some(ShellApartment),
        _ => None,
    };

    let verb: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
    let file: Vec<u16> = OsStr::new(target).encode_wide().chain(Some(0)).collect();
    // SAFETY: `ShellExecuteW` receives valid NUL-terminated UTF-16 pointers and NULL handles.
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if rc <= 32 {
        return Err(
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                .replace("{e}", &format!("ShellExecuteW error {rc}")),
        );
    }
    Ok(())
}

/// Safely open an application-owned local file or directory (without invoking `cmd.exe /C start`).
pub(crate) fn open_trusted_path(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let target = path.to_string_lossy();
        shell_execute_open(&target)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("--")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                    .replace("{e}", &e.to_string())
            })
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let target = path.to_string_lossy();
        std::process::Command::new("xdg-open")
            .arg(target.as_ref())
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                    .replace("{e}", &e.to_string())
            })
    }
}

fn open_with_system(path: &str) -> Result<(), String> {
    let target = classify_open_target(path)?;
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        match target {
            OpenTarget::Url(url) => {
                cmd.arg(&url);
            }
            OpenTarget::File(file) => {
                cmd.arg("--").arg(&file);
            }
            OpenTarget::Reveal(file) => {
                cmd.args(["-R", "--"]).arg(&file);
            }
        }
        cmd.spawn().map(|_| ()).map_err(|e| {
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                .replace("{e}", &e.to_string())
        })
    }
    #[cfg(target_os = "windows")]
    {
        match target {
            OpenTarget::Url(url) => shell_execute_open(&url),
            OpenTarget::File(file) => shell_execute_open(&file),
            OpenTarget::Reveal(file) => std::process::Command::new("explorer.exe")
                .arg(format!("/select,{}", file.replace('/', "\\")))
                .spawn()
                .map(|_| ())
                .map_err(|e| {
                    crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                        .replace("{e}", &e.to_string())
                }),
        }
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let arg = match target {
            OpenTarget::Url(url) => url,
            OpenTarget::File(file) => file,
            OpenTarget::Reveal(file) => std::path::Path::new(&file)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ".".to_string()),
        };
        std::process::Command::new("xdg-open")
            .arg(&arg)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                crate::i18n::tr(crate::i18n::Lang::current(), "cmd.openFailed")
                    .replace("{e}", &e.to_string())
            })
    }
}

pub(crate) fn image_mime_from_path_checked(path: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        "ico" => Some("image/x-icon"),
        "heic" => Some("image/heic"),
        "heif" => Some("image/heif"),
        "avif" => Some("image/avif"),
        "tif" | "tiff" => Some("image/tiff"),
        _ => None,
    }
}

pub(crate) fn image_mime_from_path(path: &str) -> &'static str {
    image_mime_from_path_checked(path).unwrap_or("application/octet-stream")
}

pub(crate) fn theme_str(theme: ThemeMode) -> String {
    match theme {
        ThemeMode::System => "system",
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
    }
    .to_string()
}

// ===== 回复历史 =====

/// 历史窗口初始化负载：当前主题 + 语言 + 当前项目（用于默认过滤）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryInit {
    theme: String,
    /// 界面语言（已解析为 `en`/`zh`）。历史窗口据此 `applyLanguage`，使 `main.ts` 无需读配置
    /// （与 `agents_init` 同模式）。
    lang: String,
    /// 当前项目 key（可空）。
    project: String,
    /// 当前项目显示名（basename；可空）。
    project_name: String,
}

#[tauri::command]
pub async fn history_init(state: State<'_, AppState>) -> Result<HistoryInit, String> {
    let project = state.project.clone();
    tokio::task::spawn_blocking(move || {
        let config = AppConfig::load_without_secrets();
        HistoryInit {
            theme: theme_str(config.general.theme),
            lang: crate::i18n::Lang::resolve(&config.general.language)
                .code()
                .to_string(),
            project_name: crate::project::display_name(&project),
            project,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Agent status window initialization payload (lifecycle tracking spec D13).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsInit {
    theme: String,
    lang: String,
    /// 与弹窗一致的提交快捷键（控制台输入框 ⌘↵ 发送）。
    popup_submit_key: String,
    /// Local launchers only. Linked computers report their own capabilities in the console.
    new_task_supported: bool,
    /// Whether the Labs Agent-collaboration master switch is currently enabled.
    agent_collaboration_enabled: bool,
}

#[tauri::command]
pub async fn agents_init() -> Result<AgentsInit, String> {
    tokio::task::spawn_blocking(move || {
        let config = AppConfig::load_without_secrets();
        AgentsInit {
            theme: theme_str(config.general.theme),
            lang: crate::i18n::Lang::resolve(&config.general.language)
                .code()
                .to_string(),
            popup_submit_key: config.general.popup_submit_key.as_str().to_string(),
            new_task_supported: crate::integrations::agent_start::has_launcher(
                config.agent_tasks.terminal,
            ),
            agent_collaboration_enabled: config.agent_collaboration.enabled(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// 由 Agent 状态窗口前端在 `agents-updated` 监听就绪后调用，启动到 daemon 的快照订阅
/// （幂等）。延迟到此刻才连 daemon，是为避免 daemon 的首帧立即快照早于前端监听而丢失。
#[tauri::command]
pub fn agents_start_subscription(app: AppHandle) {
    crate::app::start_agents_subscription(app);
}

/// 把「打开窗口」请求路由到统一 GUI 宿主（spec D3）：宿主在则聚焦/新建（全局单窗），不在则拉起。
/// 失败兜底：在当前（弹窗）进程内直接建窗，保证按钮始终能开窗。整个过程在后台线程进行，
/// 避免阻塞调用方（弹窗 UI 线程）——`host_open` 在宿主冷启动时可能耗时上百毫秒到数秒。
pub(crate) fn route_open_window(
    app: AppHandle,
    kind: crate::gui_host::WindowKind,
    all: bool,
    project: Option<String>,
    target: Option<crate::gui_host::InterjectTarget>,
    todo: Option<String>,
) {
    route_open_window_as(app, kind, all, move || project, target, todo, false);
}

/// Open the History or Todos window as its reader left it: a new window restores its own memory
/// (scope, search words and filters / the selected project), and one already open is only brought
/// forward. The persistent window's sidebar buttons use it; the entries that name a session or a
/// project go through [`route_open_window`].
pub(crate) fn route_open_window_as_left(app: AppHandle, kind: crate::gui_host::WindowKind) {
    route_open_window_as(
        app,
        kind,
        matches!(kind, crate::gui_host::WindowKind::History),
        || None,
        None,
        None,
        true,
    );
}

fn route_open_window_as(
    app: AppHandle,
    kind: crate::gui_host::WindowKind,
    all: bool,
    project: impl FnOnce() -> Option<String> + Send + 'static,
    target: Option<crate::gui_host::InterjectTarget>,
    todo: Option<String>,
    keep: bool,
) {
    use crate::gui_host::WindowKind;
    std::thread::spawn(move || {
        let project = project();
        let sent = if keep {
            crate::gui_host::host_open_as_left(kind)
        } else {
            crate::gui_host::host_open(kind, all, project.clone(), target.clone(), todo.clone())
        };
        if sent.is_ok() {
            return;
        }
        let cfg = AppConfig::load_without_secrets();
        let fallback = app.clone();
        let _ = app.run_on_main_thread(move || {
            // 兜底在弹窗进程内建窗：沿用进程内置顶判定（有弹窗且置顶 → 浮于其上）。
            let pin = crate::app::popup_pin(&fallback, &cfg);
            let _ = match kind {
                WindowKind::Settings => {
                    // `project` 槽位在设置窗口语义下是「初始定位 tab」（同 gui_host::open_window）。
                    crate::app::create_settings_window(&fallback, &cfg, pin, project.as_deref())
                }
                WindowKind::History => crate::app::create_history_window(
                    &fallback,
                    &cfg,
                    all,
                    project.as_deref(),
                    None,
                    keep,
                    pin,
                ),
                WindowKind::Agents => crate::app::create_agents_window(
                    &fallback,
                    &cfg,
                    crate::app::AgentsOpenTarget::Session(
                        target.as_ref().map(|t| t.session.as_str()),
                    ),
                    None,
                    pin,
                ),
                WindowKind::Interject => match &target {
                    Some(t) => crate::app::create_interject_window(&fallback, &cfg, t, None, pin),
                    None => Ok(false),
                },
                // `project` 槽位在待办窗口语义下是「预选项目 key」。
                WindowKind::Todos => crate::app::create_todos_window(
                    &fallback,
                    &cfg,
                    project.as_deref(),
                    todo.as_deref(),
                    pin,
                ),
                // Route NewTask openings directly into the Agents window's embedded New Task pane.
                WindowKind::NewTask => crate::app::create_agents_window(
                    &fallback,
                    &cfg,
                    crate::app::AgentsOpenTarget::NewTask {
                        project: project.as_deref(),
                        todo: todo.as_deref(),
                    },
                    None,
                    pin,
                ),
                WindowKind::ForkTask => match &target {
                    Some(t) => {
                        crate::app::create_fork_task_window(&fallback, &cfg, &t.session, pin)
                    }
                    None => Ok(false),
                },
                // `project` slot = the wizard page to show.
                WindowKind::Setup => {
                    crate::app::create_setup_window(&fallback, &cfg, project.as_deref(), pin)
                }
            };
        });
    });
}

fn history_open_target(
    project: &str,
    agent_kind: Option<&str>,
    agent_session_id: Option<&str>,
    mcp_instance_id: Option<&str>,
) -> Option<crate::gui_host::HistoryOpenTarget> {
    fn nonempty(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|value| !value.is_empty())
    }
    if let (Some(agent_kind), Some(session_id)) = (nonempty(agent_kind), nonempty(agent_session_id))
    {
        return Some(crate::gui_host::HistoryOpenTarget::Agent {
            agent_kind: agent_kind.to_string(),
            session_id: session_id.to_string(),
            from_ms: None,
            to_ms: None,
        });
    }
    nonempty(mcp_instance_id).and_then(|instance_id| {
        let project = project.trim();
        (!project.is_empty()).then(|| crate::gui_host::HistoryOpenTarget::Mcp {
            project: project.to_string(),
            instance_id: instance_id.to_string(),
        })
    })
}

fn effective_popup_history_context(
    app: &AppHandle,
    state: &State<AppState>,
) -> (String, Option<crate::gui_host::HistoryOpenTarget>) {
    if let Some(warm) = app.try_state::<crate::app::WarmPopup>() {
        if let Some(show) = warm.show.lock().ok().and_then(|show| show.clone()) {
            let target = history_open_target(
                &show.project,
                show.agent_kind.as_deref(),
                show.agent_session_id.as_deref(),
                show.mcp_instance_id.as_deref(),
            );
            return (show.project, target);
        }
    }
    let target = history_open_target(
        &state.project,
        state.agent_kind.as_deref(),
        state.agent_session_id.as_deref(),
        state.mcp_instance_id.as_deref(),
    );
    (state.project.clone(), target)
}

fn route_open_history_window(
    app: AppHandle,
    project: String,
    target: Option<crate::gui_host::HistoryOpenTarget>,
) {
    std::thread::spawn(move || {
        if crate::gui_host::host_open_history(Some(project.clone()), target.clone()).is_ok() {
            return;
        }
        let fallback = app.clone();
        let _ = app.run_on_main_thread(move || {
            let cfg = AppConfig::load_without_secrets();
            let pin = crate::app::popup_pin(&fallback, &cfg);
            let _ = crate::app::create_history_window(
                &fallback,
                &cfg,
                false,
                Some(project.as_str()),
                target.as_ref(),
                false,
                pin,
            );
        });
    });
}

/// Resolve the popup's daemon-validated Agent Window target. Warm helpers keep per-request context
/// in `WarmPopup.show`; cold helpers keep it in `AppState`.
fn effective_popup_agent_console_session(
    app: &AppHandle,
    state: &State<AppState>,
) -> Option<String> {
    if let Some(w) = app.try_state::<crate::app::WarmPopup>() {
        if let Some(session_id) = w.show.lock().ok().and_then(|show| {
            show.as_ref()
                .and_then(|payload| payload.agent_console_session_id.clone())
        }) {
            return Some(session_id);
        }
    }
    state.agent_console_session_id.clone()
}

/// Open or focus the Agent Window at the exact session matched by the daemon for this popup.
/// The frontend supplies no session identifier of its own; absence means the shortcut is invalid.
#[tauri::command]
pub fn open_agent_console(
    app: AppHandle,
    state: State<AppState>,
    request_id: Option<String>,
) -> Result<(), String> {
    let session_id = if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        inbox
            .request(
                request_id
                    .as_deref()
                    .ok_or("shared popup requires a request ID")?,
            )?
            .agent_console_session_id
    } else {
        effective_popup_agent_console_session(&app, &state)
    }
    .filter(|session_id| !session_id.trim().is_empty())
    .ok_or_else(|| "no matched agent session".to_string())?;
    route_open_window(
        app,
        crate::gui_host::WindowKind::Agents,
        false,
        None,
        Some(crate::gui_host::InterjectTarget {
            session: session_id,
            agent: None,
            cwd: None,
        }),
        None,
    );
    Ok(())
}

/// Open (or focus) the Agents Console targeting a specific Mac host and optional session.
#[tauri::command]
pub async fn open_console_target(
    app: AppHandle,
    target_host: Option<String>,
    session: Option<String>,
) -> Result<(), String> {
    let host = target_host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_owned);
    let session = session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if app.try_state::<crate::app::gui_host::HostState>().is_some() {
        let app2 = app.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let cfg = crate::config::AppConfig::load_without_secrets();
            let pin_above_popup = crate::app::gui_host::should_pin_above_popup(&app2, &cfg);
            let result = crate::app::create_agents_window(
                &app2,
                &cfg,
                crate::app::AgentsOpenTarget::Session(session.as_deref()),
                host.as_deref(),
                pin_above_popup,
            );
            match result {
                Ok(created) => {
                    crate::app::gui_host::finish_hosted_window_open(
                        &app2,
                        &cfg,
                        "agents",
                        created,
                        pin_above_popup,
                    );
                    let _ = tx.send(Ok(()));
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                }
            }
        })
        .map_err(|e| e.to_string())?;
        return rx.await.map_err(|e| e.to_string())?;
    }
    if host.is_none() && session.is_none() {
        let _ = crate::gui_host::host_open(
            crate::gui_host::WindowKind::Agents,
            false,
            None,
            None,
            None,
        );
        return Ok(());
    }
    let target = crate::gui_host::TargetWindow {
        kind: crate::gui_host::WindowKind::Agents,
        target_host: host.unwrap_or_else(|| "local".to_owned()),
        project: None,
        todo: None,
        session,
    };
    let _ = crate::gui_host::open_target(target).await;
    Ok(())
}

/// 从弹窗导航栏打开独立历史窗口：路由到统一宿主（全局单窗），默认过滤到弹窗所属项目。
/// `keep`: neutral open from the persistent window's sidebar (focus without resetting when open,
/// or start on all projects/sessions when closed).
#[tauri::command]
pub fn open_history(
    app: AppHandle,
    state: State<AppState>,
    request_id: Option<String>,
    keep: Option<bool>,
) -> Result<(), String> {
    if keep.unwrap_or(false) {
        route_open_window_as_left(app, crate::gui_host::WindowKind::History);
        return Ok(());
    }
    if request_id.is_none()
        && app
            .try_state::<crate::app::popup_inbox::Inbox>()
            .is_some_and(|i| i.persistent())
    {
        route_open_window_as_left(app, crate::gui_host::WindowKind::History);
        return Ok(());
    }
    let (project, target) = if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
        let show = inbox.request(
            request_id
                .as_deref()
                .ok_or("shared popup requires a request ID")?,
        )?;
        let target = history_open_target(
            &show.project,
            show.agent_kind.as_deref(),
            show.agent_session_id.as_deref(),
            show.mcp_instance_id.as_deref(),
        );
        (show.project, target)
    } else {
        effective_popup_history_context(&app, &state)
    };
    route_open_history_window(app, project, target);
    Ok(())
}

/// Opens the reply history on the automatic replies of one channel (`away` / `mute`), across all
/// projects: the "view the record" link of the away-mode banner and capsule.
#[tauri::command]
pub fn open_history_channel(app: AppHandle, channel: String) -> Result<(), String> {
    let channel = channel.trim().to_string();
    if channel.is_empty() {
        return Err("a channel is required".to_string());
    }
    route_open_history_window(
        app,
        String::new(),
        Some(crate::gui_host::HistoryOpenTarget::Channel { channel }),
    );
    Ok(())
}

/// 读取历史记录：`all` 为 true 时返回全部项目，否则按 `project`（缺省空串）过滤；按时间倒序。
#[tauri::command]
pub async fn get_history(project: Option<String>, all: bool) -> Vec<crate::history::HistoryEntry> {
    tauri::async_runtime::spawn_blocking(move || crate::history::load(project.as_deref(), all))
        .await
        .unwrap_or_default()
}

/// 历史中出现过的项目列表（供窗口下拉切换）。
#[tauri::command]
pub async fn get_history_projects() -> Vec<crate::history::ProjectInfo> {
    tauri::async_runtime::spawn_blocking(crate::history::projects)
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub async fn history_list(words: Option<Vec<String>>) -> crate::history::HistoryListResponse {
    tauri::async_runtime::spawn_blocking(move || {
        crate::history::list_projection(words.as_deref().unwrap_or_default())
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn history_search(
    revision: String,
    words: Vec<String>,
) -> crate::history::HistorySearchResponse {
    tauri::async_runtime::spawn_blocking(move || {
        crate::history::search_projection(&revision, &words)
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn history_entry(revision: String, id: String) -> crate::history::HistoryEntryResponse {
    tauri::async_runtime::spawn_blocking(move || crate::history::entry_for_revision(&revision, &id))
        .await
        .unwrap_or_default()
}

/// 当前历史总条数（设置页据此判断是否超额）。
#[tauri::command]
pub async fn history_count() -> usize {
    tauri::async_runtime::spawn_blocking(crate::history::count)
        .await
        .unwrap_or(0)
}

/// 立即把历史裁剪到 `limit` 条（设置页「立即清理」）。返回裁剪后条数。
#[tauri::command]
pub async fn trim_history(limit: u32) -> usize {
    tauri::async_runtime::spawn_blocking(move || crate::history::trim(limit))
        .await
        .unwrap_or(0)
}

/// Delete the exact history entries frozen by the UI before it opened the confirmation dialog.
#[tauri::command]
pub async fn delete_history_entries(ids: Vec<String>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::history::delete_ids(&ids).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Clear every reply-history entry and report the actual number removed.
#[tauri::command]
pub async fn clear_all_history() -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(|| {
        crate::history::clear_all().map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySessionTitleRequest {
    token: String,
    agent_kind: String,
    session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySessionTitleResult {
    token: String,
    title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct HistoryTitleKey {
    kind: crate::agents::AgentKind,
    session_id: String,
}

#[derive(Debug, Clone)]
struct CachedHistoryTitle {
    title: Option<String>,
    checked_at: Instant,
}

#[derive(Debug, Default)]
struct HistoryTitleCache {
    explicit_stamp: Option<crate::agents::session_titles::FileStamp>,
    stamp_checked_at: Option<Instant>,
    entries: HashMap<HistoryTitleKey, CachedHistoryTitle>,
}

const HISTORY_TITLE_BATCH_MAX: usize = 512;
const HISTORY_TITLE_CACHE_MAX: usize = 512;
const HISTORY_TITLE_HIT_TTL: Duration = Duration::from_secs(5 * 60);
const HISTORY_TITLE_MISS_TTL: Duration = Duration::from_secs(30);

fn history_title_cache() -> &'static std::sync::Mutex<HistoryTitleCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HistoryTitleCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HistoryTitleCache::default()))
}

fn resolve_history_session_titles_with(
    requests: Vec<HistorySessionTitleRequest>,
    now: Instant,
    force: bool,
    explicit_stamp: Option<crate::agents::session_titles::FileStamp>,
    cache: &std::sync::Mutex<HistoryTitleCache>,
    mut resolver: impl FnMut(crate::agents::AgentKind, &str) -> Option<String>,
) -> Vec<HistorySessionTitleResult> {
    let mut wanted = Vec::new();
    let mut seen_tokens = HashSet::new();
    for request in requests.into_iter().take(HISTORY_TITLE_BATCH_MAX) {
        let token = request.token.trim();
        let session_id = request.session_id.trim();
        let Some(kind) = crate::agents::AgentKind::parse(&request.agent_kind) else {
            continue;
        };
        if token.is_empty() || session_id.is_empty() || !seen_tokens.insert(token.to_string()) {
            continue;
        }
        let key = HistoryTitleKey {
            kind,
            session_id: session_id.to_string(),
        };
        wanted.push((token.to_string(), key));
    }

    let mut titles = HashMap::new();
    {
        let mut cache = cache.lock().unwrap();
        // A batch can read the stamp first but reach the cache after a newer reader.
        if cache.stamp_checked_at.is_none_or(|last| now >= last) {
            cache.stamp_checked_at = Some(now);
            if cache.explicit_stamp != explicit_stamp {
                cache.entries.clear();
                cache.explicit_stamp = explicit_stamp.clone();
            }
        }
        if !force {
            for (_, key) in &wanted {
                if let Some(entry) = cache.entries.get(key) {
                    let ttl = if entry.title.is_some() {
                        HISTORY_TITLE_HIT_TTL
                    } else {
                        HISTORY_TITLE_MISS_TTL
                    };
                    if now.saturating_duration_since(entry.checked_at) <= ttl {
                        titles.insert(key.clone(), entry.title.clone());
                    }
                }
            }
        }
    }

    // Native lookups and transcript reads can take seconds. Share even a miss within this batch.
    let mut fresh = Vec::new();
    let mut output = Vec::new();
    for (token, key) in wanted {
        let title = titles.entry(key).or_insert_with_key(|key| {
            let title = resolver(key.kind, &key.session_id)
                .map(|title| title.trim().to_string())
                .filter(|title| !title.is_empty());
            fresh.push((key.clone(), title.clone()));
            title
        });
        if let Some(title) = title {
            output.push(HistorySessionTitleResult {
                token,
                title: title.clone(),
            });
        }
    }
    if fresh.is_empty() {
        return output;
    }
    // A later batch may have invalidated the file stamp or refreshed the same session meanwhile.
    let mut cache = cache.lock().unwrap();
    if cache.explicit_stamp != explicit_stamp {
        return output;
    }
    for (key, title) in fresh {
        if cache
            .entries
            .get(&key)
            .is_none_or(|entry| entry.checked_at <= now)
        {
            cache.entries.insert(
                key,
                CachedHistoryTitle {
                    title,
                    checked_at: now,
                },
            );
        }
    }
    while cache.entries.len() > HISTORY_TITLE_CACHE_MAX {
        let Some(oldest) = cache
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.checked_at)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        cache.entries.remove(&oldest);
    }
    output
}

/// Lazily open the batch sources on the first cache miss, outside the cache lock.
fn history_title_resolver(
    codex: &crate::codex_desktop::Config,
) -> impl Fn(AgentKind, &str) -> Option<String> + '_ {
    use crate::agents::{session_titles, title};
    use std::cell::LazyCell;

    let explicit = LazyCell::new(session_titles::ExplicitTitles::snapshot);
    let threads = LazyCell::new(|| codex.thread_titles());
    move |kind, id| {
        if id.contains(['/', '\\', '\0']) || matches!(id, "." | "..") {
            return None;
        }
        if crate::development::session::native_binding_allowed(kind, id) {
            if kind == AgentKind::Antigravity {
                if let Some(name) = session_titles::antigravity_manual_title(id) {
                    return Some(title::clean_title(&name));
                }
            }
            if let Some(entry) = explicit.get_entry(kind, id) {
                // Bound development sessions must only read their own profile's transcript.
                let manual = if kind == AgentKind::Codex
                    && crate::development::session::for_native(kind, id).is_none()
                {
                    threads.as_ref().and_then(|db| db.manual_title(id))
                } else {
                    title::manual_native_title(kind, id, codex)
                };
                let chosen = session_titles::manual_title_supersedes(
                    kind,
                    &entry.title,
                    entry.baseline_native_title.as_deref(),
                    manual.as_deref(),
                )
                .unwrap_or(entry.title);
                return Some(title::clean_title(&chosen));
            }
        }
        title::resolve_title_after_explicit(kind, id, || {
            threads.as_ref().and_then(|db| db.title(id))
        })
    }
}

/// Resolve exact native Agent session titles in one best-effort cached batch.
#[tauri::command]
pub async fn resolve_history_session_titles(
    requests: Vec<HistorySessionTitleRequest>,
    force: Option<bool>,
) -> Vec<HistorySessionTitleResult> {
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let codex_config = crate::config::AppConfig::load_without_secrets().codex_desktop;
        let now = Instant::now();
        let explicit_stamp = crate::agents::session_titles::current_stamp();
        resolve_history_session_titles_with(
            requests,
            now,
            force,
            explicit_stamp,
            history_title_cache(),
            history_title_resolver(&codex_config),
        )
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] resolve_history_session_titles worker failed: {e}"))
    .unwrap_or_default()
}

/// The titles of one session, one per stretch of time, for a History request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryTitleTimelineResult {
    token: String,
    periods: Vec<crate::agents::title_history::TitlePeriod>,
}

/// Look up the title periods of the requested sessions. A session with no recorded title is left
/// out, like one with no resolvable title is left out of the title batch.
fn resolve_history_title_timelines_with(
    requests: Vec<HistorySessionTitleRequest>,
    lookup: impl FnOnce(&[(String, String)]) -> Vec<Vec<crate::agents::title_history::TitlePeriod>>,
) -> Vec<HistoryTitleTimelineResult> {
    let mut seen_tokens = HashSet::new();
    let mut wanted: Vec<(String, (String, String))> = Vec::new();
    for request in requests.into_iter().take(HISTORY_TITLE_BATCH_MAX) {
        let token = request.token.trim();
        let session_id = request.session_id.trim();
        let Some(kind) = crate::agents::AgentKind::parse(&request.agent_kind) else {
            continue;
        };
        if token.is_empty() || session_id.is_empty() || !seen_tokens.insert(token.to_string()) {
            continue;
        }
        wanted.push((
            token.to_string(),
            (kind.as_str().to_string(), session_id.to_string()),
        ));
    }
    let sessions: Vec<(String, String)> = wanted.iter().map(|(_, key)| key.clone()).collect();
    wanted
        .into_iter()
        .zip(lookup(&sessions))
        .filter(|(_, periods)| !periods.is_empty())
        .map(|((token, _), periods)| HistoryTitleTimelineResult { token, periods })
        .collect()
}

/// The titles a History window's sessions have had, in one batch. The title history is read from
/// its file, which is parsed again only when it changed, so there is nothing to cache here.
#[tauri::command]
pub async fn resolve_history_title_timelines(
    requests: Vec<HistorySessionTitleRequest>,
) -> Vec<HistoryTitleTimelineResult> {
    tauri::async_runtime::spawn_blocking(move || {
        resolve_history_title_timelines_with(requests, crate::agents::title_history::periods_for)
    })
    .await
    .unwrap_or_default()
}

/// Every title one session has had, oldest first, with how many requests it sent under each.
#[tauri::command]
pub async fn session_title_timeline(
    agent_kind: String,
    session_id: String,
) -> Vec<crate::agents::title_history::TitlePeriod> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::agents::title_history::timeline(&agent_kind, &session_id)
    })
    .await
    .unwrap_or_default()
}

/// Most sessions a History search lists by title alone.
const TITLE_SEARCH_MAX: usize = 50;

/// The sessions that ever had a title containing every word of `query`, most recently active
/// first. History uses it to list the sessions that sent no request of their own.
#[tauri::command]
pub async fn search_session_titles(
    query: String,
    limit: Option<usize>,
) -> Vec<crate::agents::title_history::FindHit> {
    let limit = limit.unwrap_or(TITLE_SEARCH_MAX).clamp(1, TITLE_SEARCH_MAX);
    tauri::async_runtime::spawn_blocking(move || crate::agents::title_history::find(&query, limit))
        .await
        .unwrap_or_default()
}

/// Open the History window on one session. With `from_ms` it shows only the requests the session
/// sent from then until `to_ms` (none: until now), which is how one title's stretch is looked up.
#[tauri::command]
pub fn open_history_session(
    app: AppHandle,
    agent_kind: String,
    session_id: String,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) -> Result<(), String> {
    let (agent_kind, session_id) = (agent_kind.trim(), session_id.trim());
    if agent_kind.is_empty() || session_id.is_empty() {
        return Err("a session is required".to_string());
    }
    route_open_history_window(
        app,
        String::new(),
        Some(crate::gui_host::HistoryOpenTarget::Agent {
            agent_kind: agent_kind.to_string(),
            session_id: session_id.to_string(),
            from_ms,
            to_ms: from_ms.and(to_ms),
        }),
    );
    Ok(())
}

// ===== 设置页命令 =====

/// Whether each channel secret is currently configured (keychain or plaintext fallback). Drives
/// the settings page "Saved" placeholder without ever exposing the secret value.
#[derive(Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsPresent {
    dingding_secret: bool,
    feishu_secret: bool,
    telegram_token: bool,
    slack_bot_token: bool,
    slack_app_token: bool,
    ios_broker_password: bool,
}

/// Settings payload: the config with secrets blanked, plus per-secret presence flags.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPayload {
    everyday_integrations_read_only: bool,
    config: AppConfig,
    secrets_present: SecretsPresent,
}

/// Per-secret edit intent sent by the settings page on save. The secret value never round-trips
/// through the config object; it is carried only here (and only for `set`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SecretAction {
    /// Keep the stored secret as-is (the user did not touch the field).
    #[default]
    Unchanged,
    /// Replace the stored secret with `value`.
    Set { value: String },
    /// Delete the stored secret from the keychain.
    Clear {
        #[serde(default)]
        strict: bool,
    },
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SecretActions {
    dingding_secret: SecretAction,
    feishu_secret: SecretAction,
    telegram_token: SecretAction,
    slack_bot_token: SecretAction,
    slack_app_token: SecretAction,
    ios_broker_password: SecretAction,
}

impl SecretActions {
    fn into_edits(self) -> [crate::config_store::SecretEdit; 6] {
        use crate::secrets;
        [
            secret_edit(secrets::ACCOUNT_DINGTALK_SECRET, self.dingding_secret),
            secret_edit(secrets::ACCOUNT_FEISHU_SECRET, self.feishu_secret),
            secret_edit(secrets::ACCOUNT_TELEGRAM_TOKEN, self.telegram_token),
            secret_edit(secrets::ACCOUNT_SLACK_BOT_TOKEN, self.slack_bot_token),
            secret_edit(secrets::ACCOUNT_SLACK_APP_TOKEN, self.slack_app_token),
            secret_edit(
                secrets::ACCOUNT_IOS_BROKER_PASSWORD,
                self.ios_broker_password,
            ),
        ]
    }
}

#[tauri::command]
pub async fn get_settings() -> Result<SettingsPayload, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut config = AppConfig::load().for_display();
        // Presence is derived from the resolved value (keychain first, plaintext fallback).
        let secrets_present = SecretsPresent {
            dingding_secret: !config.channels.dingding.client_secret.is_empty(),
            feishu_secret: !config.channels.feishu.app_secret.is_empty(),
            telegram_token: !config.channels.telegram.bot_token.is_empty(),
            slack_bot_token: !config.channels.slack.bot_token.is_empty(),
            slack_app_token: !config.channels.slack.app_token.is_empty(),
            ios_broker_password: !config.channels.ios.password.is_empty(),
        };
        // Never let resolved secrets reach the UI; the page shows a fixed-length placeholder instead.
        config.channels.dingding.client_secret.clear();
        config.channels.feishu.app_secret.clear();
        config.channels.telegram.bot_token.clear();
        config.channels.slack.bot_token.clear();
        config.channels.slack.app_token.clear();
        config.channels.ios.password.clear();
        SettingsPayload {
            // Same decision as the write path: the page must not offer what the backend refuses.
            // If it cannot be determined, the write path refuses too, so hide the Agents tab.
            everyday_integrations_read_only:
                crate::integrations::mutation_lock::everyday_changes_blocked().unwrap_or(true),
            config,
            secrets_present,
        }
    })
    .await
    .map_err(|error| error.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FastSettingsPayload {
    everyday_integrations_read_only: bool,
    config: AppConfig,
    secrets_ready: bool,
}

/// Drain all six fields, including any plaintext left by an unavailable keychain.
/// Only a fully resolved config can give authoritative presence flags.
fn redact_settings_secrets(config: &mut AppConfig) -> SecretsPresent {
    let take = |value: &mut String| !std::mem::take(value).is_empty();
    let channels = &mut config.channels;
    SecretsPresent {
        dingding_secret: take(&mut channels.dingding.client_secret),
        feishu_secret: take(&mut channels.feishu.app_secret),
        telegram_token: take(&mut channels.telegram.bot_token),
        slack_bot_token: take(&mut channels.slack.bot_token),
        slack_app_token: take(&mut channels.slack.app_token),
        ios_broker_password: take(&mut channels.ios.password),
    }
}

#[tauri::command]
pub async fn get_settings_fast() -> Result<FastSettingsPayload, String> {
    blocking_command(|| {
        let mut config = AppConfig::load_without_secrets().for_display();
        redact_settings_secrets(&mut config);
        Ok(FastSettingsPayload {
            everyday_integrations_read_only:
                crate::integrations::mutation_lock::everyday_changes_blocked().unwrap_or(true),
            config,
            secrets_ready: false,
        })
    })
    .await
}

#[tauri::command]
pub async fn get_settings_secret_presence() -> Result<SecretsPresent, String> {
    blocking_command(|| Ok(redact_settings_secrets(&mut AppConfig::load()))).await
}

/// The factory quick replies in both interface languages: the settings card shows them as the list
/// until the user edits it (docs/specs/special-replies.md D27).
#[derive(Serialize)]
pub struct QuickReplyDefaults {
    en: Vec<String>,
    zh: Vec<String>,
}

#[tauri::command]
pub fn quick_reply_defaults() -> QuickReplyDefaults {
    use crate::i18n::{quick_reply_factory, Lang};
    QuickReplyDefaults {
        en: quick_reply_factory(Lang::En),
        zh: quick_reply_factory(Lang::Zh),
    }
}

fn prepare_settings_save(
    ops: Vec<crate::config_store::ConfigPatchOp>,
) -> Result<(Vec<crate::config_store::ConfigPatchOp>, bool), String> {
    use crate::config_store::{self, ConfigPatchOp};

    crate::development::routing::require_config_writes()?;
    let mut effective_ops = Vec::with_capacity(ops.len());
    for op in ops {
        let mut validated = config_store::validate_leaf_op(&op, false)?;
        if config_store::is_dedicated_settings_path(validated.path()) {
            return Err("dedicated settings must use their own save command".into());
        }
        if config_store::is_secret_path(validated.path()) {
            return Err("secrets must be updated via secretActions".into());
        }
        if let ConfigPatchOp::Set { path, value } = &mut validated {
            if path == "general.quickReplies" {
                let list: Vec<String> =
                    serde_json::from_value(value.take()).expect("validated quick replies");
                *value = serde_json::json!(crate::config::sanitize_quick_replies(&list));
            }
        }
        effective_ops.push(validated);
    }

    let enabling_agent_tasks = effective_ops.iter().any(|op| {
        matches!(op, ConfigPatchOp::Set { path, value } if path == "agentTasks.enabled" && value == true)
    });
    let (before, provisional) = config_store::preflight_ops_with(
        |before| config_store::settings_ops(before, &effective_ops),
        false,
        |_, provisional| config_store::validate_task_lifecycle(provisional),
    )?;
    // The daemon also needs to be ready when turning off an existing Cursor guard.
    let needs_daemon = enabling_agent_tasks
        || crate::cursor_desktop::configured(&before.cursor_desktop)
        || crate::cursor_desktop::configured(&provisional.cursor_desktop);
    Ok((effective_ops, needs_daemon))
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    ops: Vec<crate::config_store::ConfigPatchOp>,
    secret_actions: SecretActions,
) -> Result<(), String> {
    let (ops, needs_daemon) = blocking_command(move || prepare_settings_save(ops)).await?;
    if needs_daemon {
        crate::client::ensure_running()
            .await
            .map_err(|error| error.to_string())?;
    }
    let general = blocking_command(move || save_settings_sync(ops, secret_actions)).await?;
    // Notify open popups only after the daemon is ready.
    let _ = app.emit("settings-updated", &general);
    // Sync GUI Host and running daemon immediately instead of waiting for OS file-watcher latency.
    if app.try_state::<crate::app::gui_host::HostState>().is_some() {
        let host = app.clone();
        let _ = tokio::task::spawn_blocking(move || crate::app::gui_host::reload_config_now(&host))
            .await;
    } else {
        tauri::async_runtime::spawn(async {
            let _ = crate::gui_host::reload_config_if_running().await;
        });
    }
    tauri::async_runtime::spawn(crate::client::notify_config_changed_if_running());
    // A language change also updates native window titles.
    let lang = crate::i18n::Lang::resolve(&general.language);
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.set_title(crate::i18n::tr(lang, "title.settings"));
    }
    // On Windows / Linux the popup title also carries the Agent session title, so rebuild it
    // instead of resetting it to the plain app name.
    crate::app::popup_title::refresh(&app, lang).await;
    Ok(())
}

fn save_settings_sync(
    ops: Vec<crate::config_store::ConfigPatchOp>,
    secret_actions: SecretActions,
) -> Result<crate::config::GeneralConfig, String> {
    use crate::config_store::{self, SecretOp};

    let secret_edits = secret_actions.into_edits();
    if ops.is_empty()
        && secret_edits
            .iter()
            .all(|edit| edit.op == SecretOp::Unchanged)
    {
        return Ok(AppConfig::load_without_secrets().general.for_display());
    }

    crate::preferences_sync::ensure_override_base_migrated()?;
    let outcome = {
        let path = crate::paths::config_file();
        let _lock = crate::file_lock::FileLock::exclusive(&path.with_extension("lock"))
            .map_err(|error| error.to_string())?;
        let outcome = config_store::edit_raw_locked_with(
            &path,
            true,
            false,
            |before| config_store::settings_ops(before, &ops),
            &secret_edits,
            false,
            |before, provisional| {
                config_store::validate_task_lifecycle(provisional)?;
                if provisional.agent_tasks.enabled {
                    crate::integrations::login_item::sync_daemon(true)
                        .map_err(|e| e.to_string())?;
                }
                if provisional.general.new_window_design != before.general.new_window_design {
                    crate::integrations::inbox_launcher::sync(
                        provisional.general.new_window_design,
                    )
                    .map_err(|e| e.to_string())?;
                }
                if before.channels.popup.remember_size && !provisional.channels.popup.remember_size
                {
                    crate::app::popup_size::flush_pending_geometry();
                }
                Ok(())
            },
        )?;

        // Keep geometry updates ordered under config.lock -> geometry io_lock -> uistate.lock.
        let before = &outcome.before.channels.popup;
        let after = &outcome.after.channels.popup;
        if !before.remember_size && after.remember_size {
            crate::app::popup_size::discard_pending_geometry();
        }
        let edited_width =
            ((before.width - after.width).abs() > f64::EPSILON).then_some(after.width);
        let edited_height =
            ((before.height - after.height).abs() > f64::EPSILON).then_some(after.height);
        if edited_width.is_some() || edited_height.is_some() {
            crate::app::popup_size::override_remembered_main_size(edited_width, edited_height);
        }
        outcome
    };
    if outcome
        .before
        .cursor_desktop
        .suppress_background_completion_follow_up
        != outcome
            .after
            .cursor_desktop
            .suppress_background_completion_follow_up
    {
        crate::cursor_desktop::sync_protection_artifacts();
    }
    Ok(outcome.after.general.for_display())
}

/// 权限授权管理面板（spec codex-permission-remember §6.3）：设置前端唯一入口，全部操作
/// 经 daemon 完成（读摘要 / 展开详情 / 重置），设置进程不直接读写 rule store 文件。
#[tauri::command]
pub async fn permission_rules_panel(
    op: crate::ipc::PermissionRulesOp,
) -> Result<crate::ipc::PermissionRulesResult, String> {
    crate::client::permission_rules_op(op).await
}

#[tauri::command]
pub async fn agent_task_workspaces(
    refresh: Option<bool>,
) -> Vec<crate::agents::workspaces::Workspace> {
    tokio::task::spawn_blocking(move || {
        if refresh.unwrap_or(false) {
            // Settings also needs hidden entries, which refresh omits from its return value.
            let _ = crate::agents::workspaces::refresh();
        }
        crate::agents::workspaces::list()
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] agent_task_workspaces worker failed: {e}"))
    .unwrap_or_default()
}

#[tauri::command]
pub async fn agent_task_workspace_add(
    path: String,
) -> Result<crate::agents::workspaces::Workspace, String> {
    blocking_command(move || crate::agents::workspaces::add(std::path::Path::new(&path), false))
        .await
}

#[tauri::command]
pub async fn agent_task_workspace_pin(path: String, pinned: bool) -> Result<(), String> {
    blocking_command(move || crate::agents::workspaces::set_pinned(&path, pinned)).await
}

#[tauri::command]
pub async fn agent_task_workspace_hide(path: String, hidden: bool) -> Result<(), String> {
    blocking_command(move || crate::agents::workspaces::set_hidden(&path, hidden)).await
}

#[tauri::command]
pub async fn agent_task_workspace_forget(path: String) -> Result<(), String> {
    blocking_command(move || crate::agents::workspaces::forget(&path)).await
}

/// The plan Cursor's own data reports, shown read-only beside the Max plan setting.
#[tauri::command]
pub async fn agent_task_cursor_plan() -> crate::agents::cursor_max::Detected {
    tokio::task::spawn_blocking(crate::agents::cursor_max::detect)
        .await
        .unwrap_or(crate::agents::cursor_max::Detected::Unknown)
}

/// What each Agent lacks before a task can start on it, with the verdict the phone and IM use
/// (`startable`, the route it would run on, and Codex's / Cursor's launch status) beside the
/// readiness fields, so Settings and the setup wizard cannot disagree with them.
#[tauri::command]
pub async fn agent_task_readiness(
    kind: Option<String>,
    force: Option<bool>,
) -> Result<Vec<crate::integrations::agent_start::AgentStart>, String> {
    let parsed = match kind {
        Some(name) => Some(parse_agent_kind(&name)?),
        None => None,
    };
    let force = force.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        // The forced read refreshes the probe cache; the launch statuses behind the verdict are
        // then read from that cache instead of looking the CLIs up a second time.
        crate::integrations::agent_start::judge(
            crate::integrations::agent_launch::collect_readiness(parsed, force),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn agent_launch_command_inspect(
    kind: String,
    command: String,
) -> Result<crate::integrations::launch_command::LaunchCommandInspectResult, String> {
    parse_agent_kind(&kind)?;
    blocking_command(move || Ok(crate::integrations::launch_command::inspect(&command))).await
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchCommandTestResult {
    pub executable: String,
    pub terminal: String,
}

#[tauri::command]
pub async fn agent_launch_command_test(
    kind: String,
    command: Option<String>,
) -> Result<LaunchCommandTestResult, String> {
    use crate::integrations::agent_launch;
    let kind = parse_agent_kind(&kind)?;
    blocking_command(move || {
        let record = agent_launch::create_test_record(kind, command.as_deref())
            .map_err(|error| error.to_string())?;
        let terminal =
            agent_launch::open_terminal_named(&record).map_err(|error| error.to_string())?;
        Ok(LaunchCommandTestResult {
            executable: record.executable,
            terminal: terminal.into(),
        })
    })
    .await
}

/// Status of optional terminal backends shown in Settings → Remote control → Agent tasks.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTaskTerminalStatus {
    pub rex_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_service: Option<crate::integrations::login_item::DaemonServiceStatus>,
}

#[tauri::command]
pub async fn agent_task_terminal_status() -> AgentTaskTerminalStatus {
    tokio::task::spawn_blocking(|| AgentTaskTerminalStatus {
        rex_available: crate::integrations::rex::is_available(),
        daemon_service: crate::integrations::login_item::daemon_service_status(),
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] agent_task_terminal_status worker failed: {e}"))
    .unwrap_or(AgentTaskTerminalStatus {
        rex_available: false,
        daemon_service: None,
    })
}

/// Open a harmless platform terminal self-check. It never resolves or starts an Agent binary.
#[tauri::command]
pub async fn agent_task_test_terminal() -> Result<(), String> {
    blocking_command(move || {
        crate::integrations::agent_launch::test_terminal().map_err(|error| error.to_string())
    })
    .await
}

// ===== 「新建 Agent 任务」窗口（spec gui-agent-task-launch）=====

/// 新建任务窗口初始化负载。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskInit {
    theme: String,
    lang: String,
    /// 与弹窗一致的提交快捷键（⌘↵ 启动任务）。
    popup_submit_key: String,
    /// `agentTasks.permissionPrompt`：`ask` / `agent-default` / `yolo`（G6）。
    permission_prompt: String,
}

#[tauri::command]
pub async fn new_task_init() -> Result<NewTaskInit, String> {
    tokio::task::spawn_blocking(move || {
        let config = AppConfig::load_without_secrets();
        let permission_prompt = match config.agent_tasks.permission_prompt {
            crate::config::AgentTaskPermission::Ask => "ask",
            crate::config::AgentTaskPermission::AgentDefault => "agent-default",
            crate::config::AgentTaskPermission::Yolo => "yolo",
        };
        NewTaskInit {
            theme: theme_str(config.general.theme),
            lang: crate::i18n::Lang::resolve(&config.general.language)
                .code()
                .to_string(),
            popup_submit_key: config.general.popup_submit_key.as_str().to_string(),
            permission_prompt: permission_prompt.to_string(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// 新建任务窗口的项目下拉候选。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskProject {
    /// workspace 路径（canonical cwd，保留子目录/worktree 语义）或待办项目 git 根。
    pub path: String,
    /// 显示名（basename）。
    pub label: String,
    /// 置顶 workspace（排序已体现；前端加 ★ 前缀）。
    pub pinned: bool,
    /// `workspace`（最近 workspace 索引）或 `todos`（仅存在于待办存储）。
    pub source: String,
}

/// workspace 索引（refresh/list 已按 pinned → last_used 排序）在前，仅存在于待办存储的
/// git 根在后（spec §4）；按路径去重、过滤 hidden 与不存在目录。
fn build_new_task_projects(
    workspaces: Vec<crate::agents::workspaces::Workspace>,
    todo_projects: Vec<String>,
) -> Vec<NewTaskProject> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for workspace in workspaces {
        if workspace.hidden || !std::path::Path::new(&workspace.path).is_dir() {
            continue;
        }
        if seen.insert(workspace.path.clone()) {
            out.push(NewTaskProject {
                label: workspace.label,
                pinned: workspace.pinned,
                source: "workspace".into(),
                path: workspace.path,
            });
        }
    }
    let mut todo_keys: Vec<String> = todo_projects
        .into_iter()
        .filter(|key| std::path::Path::new(key).is_dir() && !seen.contains(key))
        .collect();
    todo_keys.sort();
    todo_keys.dedup();
    for key in todo_keys {
        out.push(NewTaskProject {
            label: crate::project::display_name(&key),
            pinned: false,
            source: "todos".into(),
            path: key,
        });
    }
    out
}

/// 当前有待办的项目 key（git 根）。iCloud 同步的「本机没有目录」项目（虚拟 key）不是可启动任务的
/// 目录，不列入。
fn todo_project_keys() -> Vec<String> {
    crate::todos::all()
        .into_iter()
        .filter(|(key, entries)| {
            !entries.is_empty() && !crate::todo_sync::cloudkeys::is_virtual(key)
        })
        .map(|(key, _)| key)
        .collect()
}

/// The model, effort, Fast and Max settings of the selected Agent's current launch route.
#[tauri::command]
pub async fn new_task_options(
    kind: String,
    force_reload: Option<bool>,
) -> Result<crate::agents::task_options::TaskOptions, String> {
    let kind = crate::agents::AgentKind::parse(&kind).ok_or("unknown agent kind")?;
    crate::agents::task_options::options(kind, force_reload.unwrap_or(false)).await
}

/// 项目候选（本地快路径）：workspace 索引 + 待办项目，供首屏即时填充。
#[tauri::command]
pub async fn new_task_projects() -> Vec<NewTaskProject> {
    tokio::task::spawn_blocking(move || {
        build_new_task_projects(crate::agents::workspaces::list(), todo_project_keys())
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] new_task_projects worker failed: {e}"))
    .unwrap_or_default()
}

/// 项目候选（含五家有界冷扫描合并，与 IM `/new` 的 `workspaces::refresh()` 同源）。
/// 前端首屏后后台调用，完成后无感刷新下拉。
#[tauri::command]
pub async fn new_task_projects_refreshed() -> Vec<NewTaskProject> {
    tokio::task::spawn_blocking(|| {
        build_new_task_projects(crate::agents::workspaces::refresh(), todo_project_keys())
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] new_task_projects_refreshed worker failed: {e}"))
    .unwrap_or_default()
}

/// 目录 → 项目 key（git 根，回退自身）。新建任务窗口按所选 workspace 读取所属项目待办。
#[tauri::command]
pub async fn project_key_of(dir: String) -> String {
    tokio::task::spawn_blocking(move || crate::project::detect_from(std::path::Path::new(&dir)))
        .await
        .inspect_err(|e| eprintln!("[askhuman] project_key_of worker failed: {e}"))
        .unwrap_or_default()
}

#[tauri::command]
pub async fn new_task_skills(
    workspace: String,
    kind: String,
    force_reload: Option<bool>,
) -> Result<crate::agents::skill_catalog::TaskSkillsResult, String> {
    let kind = crate::agents::AgentKind::parse(&kind).ok_or("unknown agent kind")?;
    tokio::task::spawn_blocking(move || {
        let route = crate::codex_desktop::resolve_launch(kind, None, None)?;
        crate::agents::skill_catalog::list_task_skills(
            kind,
            route,
            std::path::Path::new(&workspace),
            force_reload.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

struct PreparedTaskAttachments {
    files: Vec<String>,
    temp_dir: Option<std::path::PathBuf>,
}

impl PreparedTaskAttachments {
    fn cleanup(&self) {
        if let Some(dir) = &self.temp_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn validate_task_attachment_inputs(
    file_paths: &[String],
    pasted_images: &[crate::models::ImageAttachment],
) -> Result<(), String> {
    if pasted_images
        .iter()
        .any(|image| !image.media_type.starts_with("image/"))
    {
        return Err("a clipboard attachment must be an image".to_string());
    }
    if file_paths.len().saturating_add(pasted_images.len())
        > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
    {
        return Err(format!(
            "a task can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }
    if file_paths.iter().any(|path| path.contains(['\0', '\r'])) {
        return Err("attachment payload contains unsupported control characters".to_string());
    }
    Ok(())
}

fn prepare_task_attachments(
    file_paths: &[String],
    pasted_images: Vec<crate::models::ImageAttachment>,
    prefix: &str,
    stable_request_id: Option<&str>,
    existing_files: &[String],
) -> Result<PreparedTaskAttachments, String> {
    validate_task_attachment_inputs(file_paths, &pasted_images)?;
    if file_paths.is_empty() && pasted_images.is_empty() {
        return Ok(PreparedTaskAttachments {
            files: Vec::new(),
            temp_dir: None,
        });
    }
    let lang = crate::i18n::Lang::current();
    let mut files: Vec<String> = crate::cli::file_attachment::resolve(file_paths, lang)?
        .into_iter()
        .map(|attachment| attachment.path)
        .collect();
    let mut seen = std::collections::HashSet::new();
    files.retain(|path| seen.insert(path.clone()));

    let existing_set: std::collections::HashSet<&str> =
        existing_files.iter().map(String::as_str).collect();
    let extra_path_count = files
        .iter()
        .filter(|path| !existing_set.contains(path.as_str()))
        .count();
    if existing_files
        .len()
        .saturating_add(extra_path_count)
        .saturating_add(pasted_images.len())
        > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
    {
        return Err(format!(
            "a task can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }

    let temp_dir = if !pasted_images.is_empty() {
        let pasted_images = normalize_pasted_image_filenames(pasted_images);
        if let Some(request_id) = stable_request_id {
            // Desktop create retries reuse `operation_id`; save_resumable writes deterministic
            // paths under `temp/askhuman/<operation_id>/q1/` so receipts see identical payloads,
            // and daemon temp GC reaps them alongside `todo-files/`.
            let saved =
                crate::cli::image_writer::save_resumable(&pasted_images, request_id, 0, lang)
                    .map_err(|error| error.to_string())?;
            let resolved = crate::cli::file_attachment::resolve(&saved, lang)?;
            files.extend(resolved.into_iter().map(|item| item.path));
            None
        } else {
            let temp_id = format!("{prefix}-{}", uuid::Uuid::new_v4());
            let root = crate::paths::request_temp_dir(&temp_id);
            let saved = match crate::cli::image_writer::save(&pasted_images, &temp_id, 0, lang) {
                Ok(paths) => paths,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&root);
                    return Err(error.to_string());
                }
            };
            match crate::cli::file_attachment::resolve(&saved, lang) {
                Ok(resolved) => files.extend(resolved.into_iter().map(|item| item.path)),
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&root);
                    return Err(error);
                }
            }
            Some(root)
        }
    } else {
        None
    };
    let mut final_seen = std::collections::HashSet::new();
    files.retain(|path| final_seen.insert(path.clone()));
    Ok(PreparedTaskAttachments { files, temp_dir })
}

fn merge_task_files(target: &mut Vec<String>, extra: Vec<String>) -> Result<(), String> {
    let mut seen: std::collections::HashSet<String> = target.iter().cloned().collect();
    for path in extra {
        if seen.insert(path.clone()) {
            target.push(path);
        }
    }
    if target.len() > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO {
        return Err(format!(
            "a task can have at most {} attachments",
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        ));
    }
    Ok(())
}

async fn resolve_local_terminal_workspace_trust(
    kind: crate::agents::AgentKind,
    workspace: &str,
    yolo: bool,
) -> Result<bool, String> {
    let cwd = std::path::Path::new(workspace).to_owned();
    let cfg = tokio::task::spawn_blocking(AppConfig::load_without_secrets)
        .await
        .map_err(|e| e.to_string())?;
    resolve_local_terminal_workspace_trust_with(
        kind,
        cwd,
        yolo,
        cfg,
        None,
        crate::client::run_confirm_async,
    )
    .await
}

async fn resolve_local_terminal_workspace_trust_with<Confirm, ConfirmFut>(
    kind: crate::agents::AgentKind,
    cwd: std::path::PathBuf,
    yolo: bool,
    cfg: AppConfig,
    test_roots: Option<crate::integrations::workspace_trust::TrustRoots>,
    confirm: Confirm,
) -> Result<bool, String>
where
    Confirm: FnOnce(crate::ipc::ConfirmTask) -> ConfirmFut,
    ConfirmFut: std::future::Future<Output = Option<crate::models::ConfirmResult>>,
{
    use crate::integrations::workspace_trust::{
        self, StandaloneTrustAction, TrustAssessment, TrustRoots,
    };
    if !workspace_trust::supports_terminal_trust(kind) {
        return Ok(false);
    }
    let workspace = cwd.to_string_lossy().into_owned();
    let lang = crate::i18n::Lang::resolve(&cfg.general.language);
    let inherit = cfg.agent_collaboration.inherit_worktree_trust;
    let roots = test_roots
        .clone()
        .unwrap_or_else(|| TrustRoots::live_for(kind, &cfg));
    let (assessment, cwd) = tokio::task::spawn_blocking(move || {
        let assessment = workspace_trust::assess_with_roots(kind, &cwd, inherit, yolo, &roots);
        (assessment, cwd)
    })
    .await
    .map_err(|e| e.to_string())?;
    match assessment {
        TrustAssessment::NotApplicable | TrustAssessment::AlreadyTrusted => return Ok(false),
        TrustAssessment::InheritableWorktree { .. } | TrustAssessment::YoloCleanDirectory => {}
        TrustAssessment::Untrusted | TrustAssessment::Distrusted => {
            let task = crate::client::new_task_trust_confirm(lang, kind, &workspace, &assessment);
            let result = confirm(task).await;
            match result.and_then(|r| StandaloneTrustAction::from_action_id(&r.action_id)) {
                Some(StandaloneTrustAction::TrustAndLaunch) => {}
                Some(StandaloneTrustAction::LaunchInTerminal) => return Ok(false),
                Some(StandaloneTrustAction::Cancel) | None => {
                    return Err("workspaceTrustDeclined".into())
                }
            }
        }
    }
    let outcome = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some(roots) = test_roots {
            return workspace_trust::grant_checked_with_roots(kind, &cwd, &roots, &assessment);
        }
        #[cfg(not(test))]
        let _ = test_roots;
        workspace_trust::grant_live(kind, &cwd, &cfg, &assessment)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))?;
    Ok(outcome.pass_pi_approve_flag)
}

/// Start a task through the same private LaunchRecord and platform-terminal bridge used by IM.
/// Same-project tasks carry a link in `task`. Only snapshot launches supply a todo ID
/// for attachment delivery and removal from the source project after a successful launch.
/// A `mark` is put on the task's session when its Agent first reports; only terminal tasks carry
/// one, since a desktop task has no launch id to find its session by.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn new_task_launch(
    workspace: String,
    kind: String,
    permission: String,
    task: String,
    todo_project: Option<String>,
    todo_id: Option<String>,
    todo_attachments: Option<Vec<crate::todo_attachments::TodoAttachmentSnapshot>>,
    launch_target: Option<crate::codex_desktop::LaunchTarget>,
    operation_id: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    speed: Option<crate::agents::model_catalog::TaskSpeed>,
    allow_max: Option<bool>,
    skills: Option<Vec<String>>,
    mark: Option<crate::agents::session_marks::Mark>,
    file_paths: Option<Vec<String>>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
) -> Result<(), String> {
    use crate::agents::skill_catalog::{
        compose_task_prompt, compose_terminal_task, derive_clean_title, resolve_selected_skills,
    };
    use crate::integrations::agent_launch;

    let parsed_kind = crate::agents::AgentKind::parse(&kind).ok_or("unknown agent kind")?;
    let permission_mode = match permission.as_str() {
        "agent-default" => crate::integrations::agent_launch::LaunchPermission::AgentDefault,
        "yolo" => crate::integrations::agent_launch::LaunchPermission::Yolo,
        _ => return Err("permission choice is required".to_string()),
    };
    if !agent_launch::permission_choice(parsed_kind)
        && permission_mode != crate::integrations::agent_launch::LaunchPermission::AgentDefault
    {
        return Err("Pi does not expose a built-in permission mode; use AgentDefault".to_string());
    }
    let skills = skills.unwrap_or_default();
    let file_paths = file_paths.unwrap_or_default();
    let pasted_images = pasted_images.unwrap_or_default();
    validate_task_attachment_inputs(&file_paths, &pasted_images)?;
    agent_launch::validate_task_body(&task, !skills.is_empty())?;
    let allow_max = allow_max.unwrap_or(false);
    if parsed_kind != crate::agents::AgentKind::Cursor && allow_max {
        return Err("Only Cursor tasks take a Max choice".to_string());
    }
    let wanted = crate::agents::model_catalog::ModelChoice {
        model: model
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        effort: effort
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        speed,
    };
    wanted.check_for(parsed_kind)?;
    let op_id = operation_id.clone();
    let cwd = workspace.clone();
    let (resolved, skills) = tokio::task::spawn_blocking(move || {
        let route =
            crate::codex_desktop::resolve_launch(parsed_kind, op_id.as_deref(), launch_target)?;
        let skills =
            resolve_selected_skills(parsed_kind, route, std::path::Path::new(&cwd), &skills)?;
        Ok::<_, String>((route, skills))
    })
    .await
    .map_err(|e| e.to_string())??;
    let choice =
        crate::agents::task_options::validate(parsed_kind, resolved, &workspace, wanted).await?;
    if resolved == crate::codex_desktop::LaunchTarget::Desktop {
        if !matches!(
            parsed_kind,
            crate::agents::AgentKind::Codex
                | crate::agents::AgentKind::Cursor
                | crate::agents::AgentKind::Antigravity
                | crate::agents::AgentKind::Dsh
        ) {
            return Err(
                "Only Codex, Cursor, Antigravity and DeepSeek Harness support desktop tasks".into(),
            );
        }
        let id = operation_id.ok_or("Desktop tasks require a stable operation ID")?;
        uuid::Uuid::parse_str(&id).map_err(|_| "Invalid operation ID")?;
        if parsed_kind == crate::agents::AgentKind::Cursor {
            // The form already refuses a model that needs Max; this is the same check in the
            // words of the user's language, before the daemon is asked or files are staged.
            let (planned_model, planned_max) = (choice.model.clone(), allow_max);
            let planned = tokio::task::spawn_blocking(move || {
                crate::cursor_desktop::plan(planned_model.as_deref(), planned_max)
            })
            .await
            .map_err(|e| e.to_string())?;
            match planned {
                Err(crate::cursor_desktop::PlanError::MaxRequired(required)) => {
                    return Err(required.guidance(crate::i18n::Lang::current()));
                }
                Err(error) => return Err(error.to_string()),
                Ok(_) => {}
            }
        }
        let todo_project_for_stage = todo_project.clone();
        let todo_id_for_stage = todo_id.clone();
        let todo_attachments_for_stage = todo_attachments.unwrap_or_default();
        let delivery_id = id.clone();
        let delivery = tokio::task::spawn_blocking(move || {
            let mut delivery = if let (Some(project), Some(todo)) = (
                todo_project_for_stage.as_deref(),
                todo_id_for_stage.as_deref(),
            ) {
                crate::todos::prepare_delivery_consistent(
                    project,
                    todo,
                    &todo_attachments_for_stage,
                    &delivery_id,
                )
            } else {
                crate::todo_attachments::TodoDelivery::default()
            };
            if !delivery.warnings.is_empty() {
                return Err(delivery.warnings.join("\n"));
            }
            let prepared = prepare_task_attachments(
                &file_paths,
                pasted_images,
                "task-paste",
                Some(&delivery_id),
                &delivery.files,
            )?;
            merge_task_files(&mut delivery.files, prepared.files)?;
            Ok::<_, String>(delivery)
        })
        .await
        .map_err(|e| e.to_string())??;
        let title = derive_clean_title(&task, &skills);
        let result = if parsed_kind == crate::agents::AgentKind::Cursor {
            crate::client::cursor_desktop(crate::cursor_desktop::Operation::Create {
                cwd: workspace,
                text: compose_task_prompt(
                    parsed_kind,
                    resolved,
                    &skills,
                    &task,
                    &delivery.files,
                    &[],
                ),
                permission,
                id,
                model: choice.model,
                allow_max,
                title,
                dry_run: false,
            })
            .await
            .map(|_| ())
        } else if parsed_kind == crate::agents::AgentKind::Antigravity {
            // The daemon creates it through the folder's sidecar; an `Err` is the reason in the
            // user's language.
            crate::client::antigravity_desktop(crate::antigravity_desktop::Operation::Create(
                crate::antigravity_desktop::CreateRequest {
                    cwd: workspace,
                    text: compose_task_prompt(
                        parsed_kind,
                        resolved,
                        &skills,
                        &task,
                        &delivery.files,
                        &[],
                    ),
                    permission,
                    id,
                    model: choice.model,
                    title,
                    dry_run: false,
                },
            ))
            .await
            .map(|_| ())
        } else if parsed_kind == crate::agents::AgentKind::Dsh {
            // A host that is already running creates it; an `Err` is the reason in the user's
            // language.
            crate::client::dsh_operation(crate::dsh_host::Operation::Create(
                crate::dsh_host::NewTask {
                    operation_id: id,
                    directory: workspace,
                    prompt: compose_task_prompt(
                        parsed_kind,
                        resolved,
                        &skills,
                        &task,
                        &delivery.files,
                        &[],
                    ),
                    title,
                    model: choice.model,
                    reasoning_effort: choice.effort,
                    permission: (permission == "yolo")
                        .then(|| crate::dsh_host::YOLO_PRESET.to_string()),
                },
            ))
            .await
            .map(|_| ())
        } else {
            crate::client::codex_desktop(crate::codex_desktop::Operation::Create {
                cwd: workspace,
                text: compose_task_prompt(parsed_kind, resolved, &skills, &task, &[], &[]),
                files: delivery.files,
                permission,
                id,
                model: choice.model,
                effort: choice.effort,
                speed: choice.speed,
                skills: skills.iter().map(Into::into).collect(),
            })
            .await
            .map(|_| ())
        };
        // Keep staged files under `temp/askhuman/<operation_id>/` intact on Desktop IPC errors:
        // a lost response may mean the daemon already queued the task referencing those paths, and
        // a retry with the same `operation_id` reuses them via `save_resumable`. Daemon temp GC
        // reaps abandoned request directories automatically.
        result?;
        if let (Some(project), Some(todo)) = (todo_project.as_deref(), todo_id.as_deref()) {
            let _ = crate::todos::take(project, &[todo.into()]);
        }
        tokio::spawn(crate::client::activate_popup_slot());
        return Ok(());
    }
    let kind = parsed_kind;
    let workspace = std::fs::canonicalize(&workspace).map_err(|e| e.to_string())?;
    let yolo = permission_mode == crate::integrations::agent_launch::LaunchPermission::Yolo
        && agent_launch::permission_choice(kind);
    let approve_workspace = resolve_local_terminal_workspace_trust(
        kind,
        workspace
            .to_str()
            .ok_or("Workspace path is not valid UTF-8")?,
        yolo,
    )
    .await?;
    let permission = permission_mode;
    let runtime = tokio::runtime::Handle::current();
    // create_record 内部含 login-shell readiness 复检（≤2s 阻塞探测），放 blocking 线程。
    let recheck = tokio::task::spawn_blocking(move || {
        let delivery_request_id = uuid::Uuid::new_v4().to_string();
        let mut delivery =
            if let (Some(project), Some(id)) = (todo_project.as_deref(), todo_id.as_deref()) {
                crate::todos::prepare_delivery_consistent(
                    project,
                    id,
                    &todo_attachments.unwrap_or_default(),
                    &delivery_request_id,
                )
            } else {
                crate::todo_attachments::TodoDelivery::default()
            };
        let prepared = match prepare_task_attachments(
            &file_paths,
            pasted_images,
            "task-paste",
            None,
            &delivery.files,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                crate::todo_attachments::cleanup_delivery(&delivery_request_id);
                return Err(error);
            }
        };
        if let Err(error) = merge_task_files(&mut delivery.files, prepared.files.clone()) {
            prepared.cleanup();
            crate::todo_attachments::cleanup_delivery(&delivery_request_id);
            return Err(error);
        }
        let source = crate::integrations::agent_launch::LaunchSource {
            channel: "gui".to_string(),
            target: String::new(),
        };
        let prompt = compose_terminal_task(kind, &skills, task, &mut delivery);
        let record = match agent_launch::create_record_with_workspace_trust(
            source,
            &workspace,
            kind,
            permission,
            &prompt,
            &delivery.files,
            &delivery.warnings,
            &choice,
            allow_max,
            approve_workspace,
        ) {
            Ok(record) => record,
            Err(error) => {
                prepared.cleanup();
                crate::todo_attachments::cleanup_delivery(&delivery_request_id);
                return Err(format!("{error:#}"));
            }
        };
        // The daemon must hold the mark before the terminal opens: the Agent reports within
        // seconds of it. A mark that cannot be handed over does not stop the task.
        if let Some(mark) = mark {
            if let Err(error) =
                runtime.block_on(crate::client::arm_launch_mark(kind, &record.id, mark))
            {
                eprintln!("[askhuman] new task: the mark was not handed to the daemon: {error}");
            }
        }
        // Register the launch with the daemon before opening the terminal so shared-host hooks
        // (such as `codex app-server`) can match the new session back to its launch id and mark.
        runtime.block_on(crate::client::register_launch(&record));
        if let Err(error) = crate::integrations::agent_launch::open_terminal(&record) {
            runtime.block_on(crate::client::cancel_launch(record.id.clone()));
            prepared.cleanup();
            crate::todo_attachments::cleanup_delivery(&delivery_request_id);
            return Err(format!("{error:#}"));
        }
        // 成功后才出队（G7）；并发删除不报错（take 为 best-effort）。
        if let (Some(project), Some(id)) = (todo_project.as_deref(), todo_id.as_deref()) {
            if !project.is_empty() && !id.is_empty() {
                let _ = crate::todos::take(project, std::slice::from_ref(&id.to_string()));
            }
        }
        // A Cursor task that kept Max off is watched for a while after it starts.
        Ok::<_, String>(crate::agents::cursor_max::recheck::launch_of(&record))
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(launch) = recheck {
        // The window may be closed right after launching; the watch must outlive it.
        crate::app::gui_host::hold_while(crate::agents::cursor_max::recheck::after_launch(launch));
    }
    // 活跃槽切 popup（G11）：人在电脑旁，新 Agent 的提问默认弹窗。即发即走，不影响启动结果。
    tokio::spawn(crate::client::activate_popup_slot());
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkTaskSource {
    session_id: String,
    seq: u64,
    kind: String,
    title: String,
    cwd: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    forked_from_session_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkTaskInit {
    theme: String,
    lang: String,
    popup_submit_key: String,
    permission_prompt: String,
    source: ForkTaskSource,
}

fn fork_task_source(
    snapshot: &serde_json::Value,
    session_id: &str,
    active_only: bool,
) -> Result<ForkTaskSource, String> {
    let record = snapshot
        .as_array()
        .and_then(|items| {
            items.iter().find(|record| {
                record.get("sessionId").and_then(serde_json::Value::as_str) == Some(session_id)
            })
        })
        .ok_or_else(|| "source session is no longer tracked".to_string())?;
    if crate::codex_desktop::is_desktop_session(record) {
        return Err("Desktop sessions cannot be forked in a terminal".into());
    }
    let state = record
        .get("state")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if active_only && !matches!(state, "working" | "idle") {
        return Err("only working or idle sessions can be selected".into());
    }
    let kind = record
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::agents::AgentKind::parse)
        .ok_or_else(|| "unknown source Agent".to_string())?;
    let cwd = record
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .filter(|cwd| std::path::Path::new(cwd).is_dir())
        .ok_or_else(|| "source workspace is unavailable".to_string())?;
    if crate::agents::transcript_full::transcript_mtime(kind, session_id).is_none() {
        return Err("source session transcript is unavailable".into());
    }
    Ok(ForkTaskSource {
        session_id: session_id.to_string(),
        seq: record
            .get("seq")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default(),
        kind: kind.as_str().to_string(),
        title: record
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        cwd: cwd.to_string(),
        state: state.to_string(),
        forked_from_session_id: record
            .get("forkedFromSessionId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

#[tauri::command]
pub async fn fork_task_init(session: String) -> Result<ForkTaskInit, String> {
    if !crate::integrations::agent_launch::terminal_available() {
        return Err("A supported system terminal is unavailable".into());
    }
    let snapshot = crate::client::agents_snapshot_if_running()
        .await
        .ok_or_else(|| "Agent daemon is unavailable".to_string())?;
    let source = fork_task_source(&snapshot, session.trim(), true)?;
    let kind = crate::agents::AgentKind::parse(&source.kind).ok_or("unknown source Agent")?;
    let readiness = tokio::task::spawn_blocking(move || {
        crate::integrations::agent_launch::fork_readiness(kind)
    })
    .await
    .map_err(|error| error.to_string())?;
    if !readiness.ready {
        return Err(readiness.diagnostics.join("; "));
    }
    let config = AppConfig::load_without_secrets();
    let permission_prompt = match config.agent_tasks.permission_prompt {
        crate::config::AgentTaskPermission::Ask => "ask",
        crate::config::AgentTaskPermission::AgentDefault => "agent-default",
        crate::config::AgentTaskPermission::Yolo => "yolo",
    };
    Ok(ForkTaskInit {
        theme: theme_str(config.general.theme),
        lang: crate::i18n::Lang::resolve(&config.general.language)
            .code()
            .to_string(),
        popup_submit_key: config.general.popup_submit_key.as_str().to_string(),
        permission_prompt: permission_prompt.into(),
        source,
    })
}

#[tauri::command]
pub async fn fork_task_launch(
    session: String,
    permission: String,
    task: String,
    file_paths: Option<Vec<String>>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
) -> Result<(), String> {
    let permission = match permission.as_str() {
        "agent-default" => crate::integrations::agent_launch::LaunchPermission::AgentDefault,
        "yolo" => crate::integrations::agent_launch::LaunchPermission::Yolo,
        _ => return Err("permission choice is required".into()),
    };
    if task.contains('\0') {
        return Err("Fork instruction must not contain NUL characters".into());
    }
    let file_paths = file_paths.unwrap_or_default();
    let pasted_images = pasted_images.unwrap_or_default();
    validate_task_attachment_inputs(&file_paths, &pasted_images)?;
    let session = session.trim().to_string();
    let snapshot = crate::client::agents_snapshot_if_running()
        .await
        .ok_or_else(|| "Agent daemon is unavailable".to_string())?;
    // Re-resolve kind/cwd from the daemon's locked source identity. The source may have ended
    // since the window opened, but renderer-provided adapter/path values are never trusted.
    let locked_source = fork_task_source(&snapshot, &session, false)?;
    let kind = crate::agents::AgentKind::parse(&locked_source.kind)
        .ok_or_else(|| "unknown source Agent".to_string())?;
    let cwd = locked_source.cwd;
    let source = crate::integrations::agent_launch::LaunchSource {
        channel: "gui".into(),
        target: String::new(),
    };
    let (record, prepared) = tokio::task::spawn_blocking(move || {
        let prepared =
            prepare_task_attachments(&file_paths, pasted_images, "fork-paste", None, &[])?;
        let record = match crate::integrations::agent_launch::create_fork_record_with_files(
            source,
            std::path::Path::new(&cwd),
            kind,
            permission,
            &session,
            &task,
            &prepared.files,
        ) {
            Ok(record) => record,
            Err(error) => {
                prepared.cleanup();
                return Err(format!("{error:#}"));
            }
        };
        Ok::<_, String>((record, prepared))
    })
    .await
    .map_err(|error| error.to_string())??;
    crate::client::register_launch(&record).await;
    let launch_id = record.id.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::integrations::agent_launch::open_terminal(&record)
            .map_err(|error| format!("{error:#}"))
    })
    .await
    .map_err(|error| error.to_string())?;
    if result.is_err() {
        prepared.cleanup();
        crate::client::cancel_launch(launch_id).await;
    }
    result
}

/// Apply one secret's edit intent to the in-memory config field before persisting.
/// The store executes the edit only after the entire patch has passed validation.
fn secret_edit(account: &'static str, action: SecretAction) -> crate::config_store::SecretEdit {
    use crate::config_store::{SecretEdit, SecretOp};
    let op = match action {
        SecretAction::Unchanged => SecretOp::Unchanged,
        SecretAction::Set { value } => SecretOp::Set(value),
        SecretAction::Clear { strict } => SecretOp::Clear { strict },
    };
    SecretEdit { account, op }
}

/// Resolve the secret to use for a test/detect call. The settings form sends an empty secret when
/// the user kept the "Saved" placeholder; fall back to the effective secret (keychain or plaintext
/// config fallback) so they need not retype it. A non-empty `provided` always wins.
fn fallback_secret(provided: &str, pick: impl FnOnce(&AppConfig) -> String) -> String {
    if !provided.trim().is_empty() {
        return provided.to_string();
    }
    pick(&AppConfig::load())
}

/// 返回参考提示词正文：`variant = "mcp"` → MCP 版；其余（含缺省）→ CLI 版。
/// 供手动集成卡按 CLI/MCP 切换展示。
#[tauri::command]
pub async fn get_prompt(variant: Option<String>, agent: Option<String>) -> Result<String, String> {
    blocking_command(move || get_prompt_sync(variant, agent)).await
}

fn get_prompt_sync(variant: Option<String>, agent: Option<String>) -> Result<String, String> {
    let kind = agent
        .as_deref()
        .map(|name| {
            crate::agents::AgentKind::parse(name).ok_or_else(|| format!("unknown agent: {name}"))
        })
        .transpose()?;
    Ok(match (variant.as_deref(), kind) {
        (_, Some(crate::agents::AgentKind::Grok)) => crate::prompts::grok_skill_body(),
        (Some("mcp"), Some(kind)) => crate::prompts::mcp_reference_for(kind),
        (_, Some(kind)) => crate::prompts::cli_reference_for(kind),
        (Some("mcp"), None) => crate::prompts::mcp_reference(),
        _ => crate::prompts::cli_reference(),
    })
}

/// Default collaboration-style paragraphs for the custom editor (aligned + autonomous).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationStyleDefaults {
    aligned: String,
    autonomous: String,
}

#[tauri::command]
pub fn collaboration_style_defaults() -> CollaborationStyleDefaults {
    CollaborationStyleDefaults {
        aligned: crate::prompts::default_aligned_collaboration_text().to_string(),
        autonomous: crate::prompts::default_autonomous_collaboration_text().to_string(),
    }
}

/// Outcome for one integrated agent. Configuration is already saved when applying begins.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationStyleApplyResult {
    pub agent: String,
    pub applied: bool,
    pub error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationStyleSaved {
    pub general: crate::config::GeneralConfig,
    pub results: Vec<CollaborationStyleApplyResult>,
}

fn apply_collaboration_target(kind: crate::agents::AgentKind) -> Result<bool, String> {
    use crate::integrations::agent_mode::{self, Mode};
    use crate::integrations::agent_rules::AgentTarget;
    let target = AgentTarget::parse(kind.as_str()).unwrap();
    if target == AgentTarget::Antigravity && !cfg!(any(unix, windows)) {
        return Ok(false);
    }
    let mode = if target == AgentTarget::Antigravity {
        agent_mode::antigravity_status()
            .map_err(|error| format!("{error:#}"))?
            .0
    } else {
        agent_mode::current(target)
    };
    if mode == Mode::None {
        return Ok(false);
    }
    if target == AgentTarget::Codex {
        // The runtime hook reads preferences on injection. Refreshing only the legacy block
        // preserves the explicit migration boundary.
        crate::integrations::codex_protocol::apply_collaboration_style()
    } else {
        agent_mode::update(target)
    }
    .map_err(|error| format!("{error:#}"))?;
    Ok(true)
}

pub(crate) fn apply_collaboration_targets(
    kinds: &[crate::agents::AgentKind],
) -> Vec<CollaborationStyleApplyResult> {
    kinds
        .iter()
        .map(|&kind| {
            let result = apply_collaboration_target(kind);
            CollaborationStyleApplyResult {
                agent: kind.as_str().to_string(),
                applied: result.as_ref().copied().unwrap_or(false),
                error: result.err(),
            }
        })
        .collect()
}

/// Compatibility entry point for setup: refresh agents that inherit the default.
pub fn collaboration_style_apply_integrations() -> Result<(), String> {
    use crate::agents::AgentKind;
    let config = AppConfig::load_without_secrets();
    let mut targets = Vec::new();
    for kind in AgentKind::ALL {
        let preference = config.general.agent_collaboration_styles.get(kind.as_str());
        if preference.and_then(|value| value.style).is_some() {
            continue;
        }
        if kind == AgentKind::Antigravity {
            if let Err(error) = crate::integrations::agent_mode::antigravity_status() {
                eprintln!("[askhuman] collaboration style: skipped Antigravity, status unreadable: {error:#}");
                continue;
            }
        }
        targets.push(kind);
    }
    let errors: Vec<_> = apply_collaboration_targets(&targets)
        .into_iter()
        .filter_map(|result| {
            result
                .error
                .map(|error| format!("{}: {error}", result.agent))
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

/// Build integration edits from the latest strict snapshot. Release both locks before refreshing
/// agent files, since the integration writers acquire their own mutation lock.
fn edit_integration_settings(
    build_ops: impl FnOnce(&AppConfig) -> Vec<crate::config_store::ConfigPatchOp>,
) -> Result<(AppConfig, AppConfig), String> {
    use crate::config_store::edit_raw_locked_with;

    crate::development::routing::require_config_writes()?;
    crate::preferences_sync::ensure_override_base_migrated()?;
    let _integration_lock = crate::integrations::mutation_lock::IntegrationMutationLock::acquire()
        .map_err(|error| format!("{error:#}"))?;
    let path = crate::paths::config_file();
    let _config_lock = crate::file_lock::FileLock::exclusive(&path.with_extension("lock"))
        .map_err(|error| error.to_string())?;
    let outcome = edit_raw_locked_with(&path, true, false, build_ops, &[], false, |_, _| Ok(()))?;
    Ok((outcome.before, outcome.after))
}

/// Merge a scoped preference into the latest config before updating the affected carriers.
#[tauri::command]
pub async fn save_collaboration_style(
    agent: Option<String>,
    style: Option<crate::config::CollaborationStyle>,
    custom_text: Option<String>,
    retry: Option<bool>,
) -> Result<CollaborationStyleSaved, String> {
    blocking_command(move || save_collaboration_style_sync(agent, style, custom_text, retry)).await
}

fn save_collaboration_style_sync(
    agent: Option<String>,
    style: Option<crate::config::CollaborationStyle>,
    custom_text: Option<String>,
    retry: Option<bool>,
) -> Result<CollaborationStyleSaved, String> {
    use crate::agents::AgentKind;
    let kind = agent
        .as_deref()
        .map(|name| AgentKind::parse(name).ok_or_else(|| format!("unknown agent: {name}")))
        .transpose()?;
    if kind.is_none() && style.is_none() {
        return Err("a default collaboration style is required".to_string());
    }
    let retry = retry.unwrap_or(false);
    let (before, after) = edit_integration_settings(|before| {
        use crate::config_store::ConfigPatchOp::{Remove, Set};
        use serde_json::json;

        // A retry refreshes the saved preference, even if the open form has gone stale.
        if retry {
            return Vec::new();
        }
        let (path, text_path) = if let Some(kind) = kind {
            let entry = format!("general.agentCollaborationStyles.{}", kind.as_str());
            (format!("{entry}.style"), format!("{entry}.customText"))
        } else {
            (
                "general.collaborationStyle".into(),
                "general.collaborationStyleCustomText".into(),
            )
        };
        let mut ops = vec![match style {
            Some(style) => Set {
                path,
                value: json!(style),
            },
            None => Remove { path },
        }];
        if let Some(text) = custom_text.filter(|text| {
            kind.is_some()
                || style == Some(crate::config::CollaborationStyle::Custom)
                || text != &before.general.collaboration_style_custom_text
        }) {
            ops.push(Set {
                path: text_path,
                value: json!(text),
            });
        }
        ops
    })?;
    let targets: Vec<_> = AgentKind::ALL
        .into_iter()
        .filter(|candidate| {
            if let Some(kind) = kind {
                return *candidate == kind;
            }
            after
                .general
                .agent_collaboration_styles
                .get(candidate.as_str())
                .and_then(|value| value.style)
                .is_none()
        })
        .filter(|&candidate| {
            crate::prompts::collaboration_section(&before, Some(candidate))
                != crate::prompts::collaboration_section(&after, Some(candidate))
                || retry
        })
        .collect();
    Ok(CollaborationStyleSaved {
        general: after.general.for_display(),
        results: apply_collaboration_targets(&targets),
    })
}

/// What saving the session title settings did: the settings as saved, and how refreshing each
/// affected Agent's instructions went (configuration is already saved when that begins).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleSaved {
    pub session_title: crate::config::SessionTitleConfig,
    pub results: Vec<CollaborationStyleApplyResult>,
}

/// The Agents whose managed instructions read differently under `after` than under `before`.
pub fn session_title_rule_changes(
    before: &crate::config::SessionTitleConfig,
    after: &crate::config::SessionTitleConfig,
) -> Vec<crate::agents::AgentKind> {
    crate::agents::AgentKind::ALL
        .into_iter()
        .filter(|kind| before.rule_for(*kind) != after.rule_for(*kind))
        .collect()
}

/// Re-render the instructions of the Agents whose title rule changed between two settings. A change
/// made outside the settings window (`config set`) refreshes them the same way.
pub fn refresh_session_title_instructions(
    before: &crate::config::SessionTitleConfig,
    after: &crate::config::SessionTitleConfig,
) -> Vec<CollaborationStyleApplyResult> {
    apply_collaboration_targets(&session_title_rule_changes(before, after))
}

#[tauri::command]
pub async fn save_agent_collaboration_settings(
    app: AppHandle,
    settings: crate::config::AgentCollaborationConfig,
    previous: Option<crate::config::AgentCollaborationConfig>,
) -> Result<crate::config::AgentCollaborationConfig, String> {
    let saved =
        blocking_command(move || save_agent_collaboration_settings_sync(settings, previous))
            .await?;
    let _ = app.emit("agent-collaboration-updated", &saved);
    crate::client::notify_config_changed_if_running().await;
    Ok(saved)
}

fn save_agent_collaboration_settings_sync(
    settings: crate::config::AgentCollaborationConfig,
    previous: Option<crate::config::AgentCollaborationConfig>,
) -> Result<crate::config::AgentCollaborationConfig, String> {
    crate::development::routing::require_config_writes()?;
    AppConfig::update_agent_collaboration(|current| {
        current.apply_settings(&previous.unwrap_or_default(), settings);
    })
    .map(crate::config::AgentCollaborationConfig::for_display)
    .map_err(|error| error.to_string())
}

/// Save the session title settings, then refresh the instructions of the Agents whose title rule
/// they changed. `retry` refreshes every integrated Agent again after an earlier failure.
#[tauri::command]
pub async fn save_session_title_settings(
    settings: crate::config::SessionTitleConfig,
    previous: Option<crate::config::SessionTitleConfig>,
    retry: Option<bool>,
) -> Result<SessionTitleSaved, String> {
    blocking_command(move || save_session_title_settings_sync(settings, previous, retry)).await
}

fn save_session_title_settings_sync(
    settings: crate::config::SessionTitleConfig,
    previous: Option<crate::config::SessionTitleConfig>,
    retry: Option<bool>,
) -> Result<SessionTitleSaved, String> {
    let (before, after) = edit_integration_settings(|before| {
        let base = previous.unwrap_or_else(|| before.session_title.clone().for_display());
        let mut ops = Vec::new();
        let mut changed = |key: &str, old: bool, new: bool| {
            if old != new {
                ops.push(crate::config_store::ConfigPatchOp::Set {
                    path: format!("sessionTitle.{key}"),
                    value: serde_json::json!(new),
                });
            }
        };
        changed("enabled", base.enabled(), settings.enabled());
        changed("syncTerminal", base.sync_terminal, settings.sync_terminal);
        changed("syncNative", base.sync_native, settings.sync_native);
        changed(
            "recordHistory",
            base.record_history,
            settings.record_history,
        );
        for kind in crate::agents::AgentKind::ALL {
            changed(
                &format!("perAgent.{}", kind.as_str()),
                base.per_agent.get(kind),
                settings.per_agent.get(kind),
            );
        }
        ops
    })?;
    let targets = if retry.unwrap_or(false) {
        crate::agents::AgentKind::ALL.to_vec()
    } else {
        session_title_rule_changes(&before.session_title, &after.session_title)
    };
    Ok(SessionTitleSaved {
        session_title: after.session_title.for_display(),
        results: apply_collaboration_targets(&targets),
    })
}

/// Forget every recorded session title change (the title history) and return how many changes
/// that was. The switch that stops new records is `sessionTitle.recordHistory`.
#[tauri::command]
pub async fn clear_session_title_history() -> Result<usize, String> {
    blocking_command(move || {
        crate::agents::title_history::clear_all().map_err(|error| error.to_string())
    })
    .await
}

/// Spawn a local settings test popup in the current process.
pub(crate) fn spawn_test_popup() {
    tauri::async_runtime::spawn(async move {
        let lang = tokio::task::spawn_blocking(crate::i18n::Lang::current)
            .await
            .unwrap_or(crate::i18n::Lang::En);
        let task =
            crate::onboarding::probe::settings_preview(&uuid::Uuid::new_v4().to_string(), lang);
        let accepted = std::sync::Mutex::new(None);
        let _ = crate::client::internal_ask(task, &accepted).await;
    });
}

/// Submit a local probe without a CLI caller or a stdout reply.
#[tauri::command]
pub async fn open_test_popup(app: AppHandle) {
    let settle_rx = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .and_then(|inbox| {
            let disk_new = crate::config::AppConfig::load_without_secrets()
                .general
                .new_window_design;
            if !disk_new {
                inbox.settle_settings_for_classic_test(&app)
            } else {
                None
            }
        });
    if let Some(rx) = settle_rx {
        let keep_warm = tokio::time::timeout(std::time::Duration::from_secs(3), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
        if keep_warm {
            spawn_test_popup();
        } else {
            // This persistent host is retiring for Classic macOS chrome: hand the probe off to
            // GUI Host so the test ask socket survives this process exiting.
            if crate::gui_host::open_test_popup().await.is_err() {
                spawn_test_popup();
                return;
            }
            if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
                inbox.finish_deferred_exit(&app);
            }
        }
        return;
    }
    spawn_test_popup();
}

/// Popup sound platform support for settings UI rendering.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupSoundSupport {
    /// `"named"` (macOS with `names`), `"toggle"` (Windows/Linux), or `"none"` (hidden).
    kind: String,
    /// Optional sound names, only non-empty for `"named"`.
    names: Vec<String>,
}

#[tauri::command]
pub async fn popup_sound_support() -> PopupSoundSupport {
    tokio::task::spawn_blocking(|| PopupSoundSupport {
        kind: crate::sound::support().to_string(),
        names: crate::sound::names(),
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] popup_sound_support worker failed: {e}"))
    .unwrap_or_else(|_| PopupSoundSupport {
        kind: "none".into(),
        names: Vec::new(),
    })
}

/// Settings preview action. Empty string does not play anything.
#[tauri::command]
pub fn play_popup_sound(name: String) {
    crate::sound::play(&name);
}

/// 实时应用主题到已打开的窗口（system→跟随系统）。
#[tauri::command]
pub fn set_theme(app: AppHandle, theme: String) {
    apply_theme_to_windows(&app, &theme);
}

/// Apply native appearance to every WebView window and refresh Solid's native safety backing.
pub(crate) fn apply_theme_to_windows(app: &AppHandle, theme: &str) {
    let t = match theme {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    for (_label, window) in app.webview_windows() {
        let _ = window.set_theme(t);
    }
    let config = AppConfig::load_without_secrets();
    if matches!(config.general.window_effect, WindowEffect::Solid) {
        crate::app::refresh_solid_window_backgrounds(
            app,
            crate::app::background_for_theme_name(theme),
        );
    }
}

/// 从弹窗导航栏打开设置窗口（同进程内创建，不影响弹窗等待）。
/// `tab` is optional: the place to open at, such as `remote/telegram` (see `src/views/settings/nav.ts`).
#[tauri::command]
pub fn open_settings(app: AppHandle, tab: Option<String>) -> Result<(), String> {
    if let Some(inbox) = app
        .try_state::<crate::app::popup_inbox::Inbox>()
        .filter(|inbox| inbox.persistent())
    {
        inbox.open_settings(&app, tab.unwrap_or_default());
        // Close any leftover standalone Settings window so two Settings panels never coexist.
        tauri::async_runtime::spawn(async {
            let _ = crate::gui_host::close_settings_if_running().await;
        });
        return Ok(());
    }
    // Route to the unified Host; fall back to an in-process window if Host startup fails.
    route_open_window(
        app,
        crate::gui_host::WindowKind::Settings,
        false,
        tab,
        None,
        None,
    );
    Ok(())
}

/// 实时切换窗口材质（纯色/模糊/玻璃）到本进程**全部**已打开 WebView 窗口（含 history/agents 等）。
/// 仅 macOS 真正切换材质。持久化由前端 `save_settings` 负责；此命令只负责即时生效。
#[tauri::command]
pub fn apply_window_effect(app: AppHandle, effect: WindowEffect) {
    crate::app::apply_window_effect_to_all(&app, effect);
}

#[derive(Serialize)]
pub struct SettingsChannelHealth {
    issues: Vec<crate::ipc::ChannelIssueInfo>,
    connected: Option<Vec<&'static str>>,
}

/// Use a single daemon response. Completeness belongs to the editable Settings form.
#[tauri::command]
pub async fn settings_channel_health() -> SettingsChannelHealth {
    let status = crate::client::request_status().await;
    let connected = status.as_ref().map(|status| {
        crate::onboarding::channels::ORDER
            .into_iter()
            .filter(|id| {
                let name = crate::cli::channel_cmd::conn_name(id);
                status.im_connections.iter().any(|live| live == name)
            })
            .collect()
    });
    SettingsChannelHealth {
        issues: status
            .map(|status| status.channel_issues)
            .unwrap_or_default(),
        connected,
    }
}

/// Channel health snapshot (R7): asks the daemon for each channel's latest unrecovered failure, which
/// the channel's settings page and the overview show. Empty when the daemon is not running or cannot
/// be reached.
#[tauri::command]
pub async fn channel_health() -> Vec<crate::ipc::ChannelIssueInfo> {
    crate::client::request_status()
        .await
        .map(|s| s.channel_issues)
        .unwrap_or_default()
}

// ===== 语音输入（macOS 26 SpeechAnalyzer，离线，经 Swift 桥） =====

/// 开始语音输入：识别结果经 `speech-committed` / `speech-volatile` 等事件回传。
/// `locale` 为 BCP-47（如 zh-CN），空串=跟随系统。仅 macOS 实现；其它平台为空操作。
#[tauri::command]
pub fn start_speech(
    #[allow(unused_variables)] app: AppHandle,
    #[allow(unused_variables)] locale: Option<String>,
) {
    #[cfg(target_os = "macos")]
    crate::speech::start(app, locale.as_deref().unwrap_or(""));
}

/// 停止语音输入。仅 macOS 实现；其它平台为空操作。
#[tauri::command]
pub fn stop_speech(#[allow(unused_variables)] app: AppHandle) {
    #[cfg(target_os = "macos")]
    crate::speech::stop();
}

/// 听写中途移动光标时：固定已写文本并重启识别会话。仅 macOS。
#[tauri::command]
pub fn flush_speech(#[allow(unused_variables)] app: AppHandle) {
    #[cfg(target_os = "macos")]
    crate::speech::flush();
}

/// 语音输入是否可用（macOS 26+）。非 macOS 或低版本返回 false。
#[tauri::command]
pub fn speech_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        return crate::speech::is_available();
    }
    #[allow(unreachable_code)]
    false
}

// ===== Agent 全局规则（Cursor / Claude Code / Codex） =====

use crate::integrations::agent_rules::{self, AgentTarget};

fn parse_agent(agent: &str) -> Result<AgentTarget, String> {
    AgentTarget::parse(agent).ok_or_else(|| {
        crate::i18n::tr(crate::i18n::Lang::current(), "cmd.unknownAgent").to_string()
    })
}

#[tauri::command]
pub async fn agent_rule_reveal(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        agent_rules::reveal(a);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agent_rule_open(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        agent_rules::open(a);
        Ok(())
    })
    .await
}

// ===== Agent 三态模式（CLI | MCP | 未集成） =====

use crate::integrations::{
    agent_ask_question, agent_context_recovery, agent_delegated, agent_mode, agent_permission,
    agent_profiles, agent_stop, antigravity_plugin, mcp_config,
};

/// 某家 Agent 的模式聚合状态（驱动设置页三态分段控件 + 产物清单）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModeStatus {
    /// 当前模式："none" | "cli" | "mcp"。
    mode: String,
    /// 当前模式下是否有产物过期 / 缺失（= 下面三个 per-artifact 标志的或）。
    needs_update: bool,
    /// 当前模式下 Rule / 超时 Hook / MCP 配置各自是否过期或缺失（驱动单项更新按钮 + 概览统计）。
    rule_needs_update: bool,
    hook_needs_update: bool,
    mcp_needs_update: bool,
    /// Rule 文件展示路径（home 折叠为 ~）。
    rule_path: String,
    rule_installed: bool,
    /// 该 Agent 是否有「超时 Hook」概念（Codex 没有）。
    timeout_hook_supported: bool,
    timeout_hook_installed: bool,
    timeout_hook_needs_update: bool,
    recovery_hook_installed: bool,
    /// PermissionRequest capability state; kept separate from the timeout hook.
    permission: agent_permission::PermissionStatus,
    permission_needs_update: bool,
    /// Stop confirmation preference; activation is integration-mode gated.
    stop: agent_stop::StopStatus,
    /// "Allow delegated runs to use AskHuman" preference (Codex only; default off = silent).
    delegated: agent_delegated::DelegatedStatus,
    /// Lifecycle tracking preference and actual artifact state inside this integration.
    lifecycle: agent_lifecycle::LifecycleStatus,
    /// Claude question takeover preference (spec claude-ask-user-question D3).
    ask_question: agent_ask_question::AskQuestionStatus,
    /// Whether automatic MCP configuration exists for this Agent.
    mcp_supported: bool,
    /// MCP 配置文件展示路径。
    mcp_config_path: String,
    mcp_config_installed: bool,
    /// Runtime file terminology and Pi compatibility diagnostics for the settings card.
    runtime_artifact_kind: String,
    agent_version: Option<String>,
    minimum_version: Option<String>,
    version_supported: bool,
    /// Antigravity only: the user switched the AskHuman plugin off inside Antigravity, so it does
    /// not run. Read from the host's configuration; nothing here writes it.
    host_plugin_disabled: bool,
    /// Antigravity MCP mode only: whether the user's "always allow" list covers the MCP tool
    /// (`None` when the question does not apply). A hint, since the host's format is private.
    mcp_grant: Option<bool>,
    /// Configured extra config directories for this agent (spec `agent-profiles-and-host-guards`, L2).
    profiles: Vec<agent_profiles::ExtraProfileStatus>,
    /// Un-enrolled directories discovered on disk (currently an external host's isolated
    /// Antigravity homes).
    discovered_profiles: Vec<agent_profiles::DiscoveredProfile>,
    /// When this Agent's own interface shows a session title written to it.
    title_native: crate::agents::native_title::Level,
}

#[tauri::command]
pub async fn agent_mode_status(agent: String) -> Result<AgentModeStatus, String> {
    tokio::task::spawn_blocking(move || agent_mode_status_sync(&agent))
        .await
        .map_err(|e| e.to_string())?
}

fn agent_mode_status_sync(agent: &str) -> Result<AgentModeStatus, String> {
    let a = parse_agent(agent)?;
    let stop_kind = parse_agent_kind(agent)?;
    let (mode, updates, rule_installed) = if a == agent_rules::AgentTarget::Antigravity {
        agent_mode::antigravity_status().map_err(|e| e.to_string())?
    } else {
        (
            agent_mode::current(a),
            agent_mode::artifact_updates(a),
            agent_rules::is_installed(a),
        )
    };
    let lifecycle = agent_lifecycle::status_for_mode(stop_kind, mode);
    let permission = agent_permission::status(a);
    let recovery = agent_context_recovery::status(a, mode);
    let permission_needs_update = permission.needs_update;
    let mcp_supported = mcp_config::supported(a);
    let host = (a == agent_rules::AgentTarget::Antigravity && mode != agent_mode::Mode::None)
        .then(antigravity_plugin::host_view);
    let profiles = agent_profiles::statuses_for_agent(a, mode);
    let discovered_profiles = agent_profiles::discover_for_agent(stop_kind);
    let any_profile_update = profiles.iter().any(|p| p.enabled && p.needs_update);
    Ok(AgentModeStatus {
        mode: mode.as_str().to_string(),
        needs_update: updates.rule || updates.hook || updates.mcp || any_profile_update,
        rule_needs_update: updates.rule,
        hook_needs_update: updates.hook,
        mcp_needs_update: updates.mcp,
        rule_path: agent_rules::display_path(a),
        rule_installed,
        timeout_hook_supported: agent_mode::timeout_hook_supported(a),
        timeout_hook_installed: agent_mode::timeout_hook_is_installed(a),
        timeout_hook_needs_update: agent_mode::timeout_hook_supported(a)
            && (!agent_mode::timeout_hook_is_installed(a)
                || agent_mode::timeout_hook_needs_update(a)),
        recovery_hook_installed: recovery.installed && !recovery.outdated,
        permission,
        permission_needs_update,
        stop: agent_stop::status(stop_kind),
        delegated: agent_delegated::status(stop_kind),
        lifecycle,
        ask_question: agent_ask_question::status(stop_kind),
        mcp_supported,
        mcp_config_path: if mcp_supported {
            mcp_config::display_path(a)
        } else {
            String::new()
        },
        mcp_config_installed: mcp_config::is_installed(a),
        // What the Agent's runtime file is called on its page: Pi's extension, DeepSeek Harness's
        // plugin, and a hook everywhere else.
        runtime_artifact_kind: match stop_kind {
            crate::agents::AgentKind::Pi => "extension",
            crate::agents::AgentKind::Dsh => "plugin",
            _ => "hook",
        }
        .to_string(),
        // Version/CLI presence is owned by `agent_task_readiness`, never by this snapshot.
        agent_version: None,
        minimum_version: None,
        version_supported: true,
        host_plugin_disabled: host.is_some_and(|host| host.plugin_disabled),
        mcp_grant: host
            .filter(|_| mode == agent_mode::Mode::Mcp)
            .map(|host| host.mcp_allowed),
        profiles,
        discovered_profiles,
        title_native: crate::agents::native_title::level(stop_kind),
    })
}

async fn integration_command<T: Send + 'static>(
    app: AppHandle,
    change: impl FnOnce(&AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    blocking_command(move || {
        let result = change(&app)?;
        crate::app::gui_host::refresh_integration_updates(&app);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_add(
    app: tauri::AppHandle,
    agent: String,
    root: String,
    label: Option<String>,
    source: Option<String>,
    enabled: Option<bool>,
) -> Result<agent_profiles::ExtraProfileStatus, String> {
    integration_command(app, move |_| {
        let target = parse_agent(&agent)?;
        let src = match source.as_deref() {
            Some("discovered") => agent_profiles::ProfileSource::Discovered,
            _ => agent_profiles::ProfileSource::Manual,
        };
        agent_profiles::add(
            target,
            std::path::Path::new(&root),
            label.as_deref(),
            src,
            enabled.unwrap_or(true),
        )
        .map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_set_enabled(
    app: tauri::AppHandle,
    agent: String,
    id: String,
    enabled: bool,
    detach: Option<bool>,
) -> Result<agent_profiles::ExtraProfileStatus, String> {
    integration_command(app, move |_| {
        let target = parse_agent(&agent)?;
        agent_profiles::set_enabled(target, &id, enabled, detach.unwrap_or(false))
            .map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_remove(
    app: tauri::AppHandle,
    agent: String,
    id: String,
    detach: Option<bool>,
) -> Result<(), String> {
    integration_command(app, move |_| {
        let target = parse_agent(&agent)?;
        agent_profiles::remove(target, &id, detach.unwrap_or(false)).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_sync(
    app: tauri::AppHandle,
    agent: String,
    id: String,
) -> Result<agent_profiles::ExtraProfileStatus, String> {
    integration_command(app, move |_| {
        let target = parse_agent(&agent)?;
        agent_profiles::sync_one(target, &id).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_dismiss_discovered(agent: String, root: String) -> Result<(), String> {
    blocking_command(move || {
        let target = parse_agent(&agent)?;
        agent_profiles::dismiss_discovered(target, std::path::Path::new(&root))
            .map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_profile_reveal(agent: String, id: String) -> Result<(), String> {
    blocking_command(move || {
        let target = parse_agent(&agent)?;
        agent_profiles::reveal(target, &id).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
pub async fn agent_permission_set(
    app: tauri::AppHandle,
    agent: String,
    enabled: bool,
) -> Result<(), String> {
    integration_command(app, move |_| {
        let a = parse_agent(&agent)?;
        agent_permission::set_enabled(a, enabled).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn agent_stop_set(agent: String, enabled: bool) -> Result<(), String> {
    blocking_command(move || {
        let _ = parse_agent(&agent)?;
        let kind =
            crate::agents::AgentKind::parse(&agent).ok_or_else(|| "unknown agent".to_string())?;
        agent_stop::set_enabled(kind, enabled).map_err(|error| error.to_string())
    })
    .await
}

/// Allow (`true`) or silence (`false`) delegated runs of an agent. A pure preference: no
/// integration artifact changes, and only runs that start afterwards are affected.
#[tauri::command]
pub async fn agent_delegated_set(agent: String, enabled: bool) -> Result<(), String> {
    blocking_command(move || {
        let _ = parse_agent(&agent)?;
        let kind =
            crate::agents::AgentKind::parse(&agent).ok_or_else(|| "unknown agent".to_string())?;
        agent_delegated::set_allowed(kind, enabled).map_err(|error| error.to_string())
    })
    .await
}

/// 一键切换到目标模式（"none"|"cli"|"mcp"）：自动卸旧装新。
#[tauri::command]
pub async fn agent_ask_question_set(agent: String, enabled: bool) -> Result<(), String> {
    blocking_command(move || {
        let _ = parse_agent(&agent)?;
        let kind =
            crate::agents::AgentKind::parse(&agent).ok_or_else(|| "unknown agent".to_string())?;
        agent_ask_question::set_enabled(kind, enabled).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn agent_mode_set(
    app: tauri::AppHandle,
    agent: String,
    mode: String,
) -> Result<(), String> {
    integration_command(app, move |_| {
        let a = parse_agent(&agent)?;
        let m = agent_mode::Mode::parse(&mode).ok_or_else(|| {
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.unknownMode").to_string()
        })?;
        agent_mode::set(a, m).map_err(|e| e.to_string())
    })
    .await
}

/// 把当前模式的全部产物刷新到最新（不切换模式）。
#[tauri::command]
pub async fn agent_mode_update(app: tauri::AppHandle, agent: String) -> Result<(), String> {
    integration_command(app, move |_| {
        let a = parse_agent(&agent)?;
        agent_mode::update(a).map_err(|e| e.to_string())
    })
    .await
}

/// 把当前模式下的单个产物（"rule" | "hook" | "mcp"）刷新到最新（不切换模式、不动其它产物）。
#[tauri::command]
pub async fn agent_mode_update_artifact(
    app: tauri::AppHandle,
    agent: String,
    artifact: String,
) -> Result<(), String> {
    integration_command(app, move |_| {
        let a = parse_agent(&agent)?;
        let art = agent_mode::Artifact::parse(&artifact).ok_or_else(|| {
            crate::i18n::tr(crate::i18n::Lang::current(), "cmd.unknownArtifact").to_string()
        })?;
        agent_mode::update_artifact(a, art).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn mcp_config_reveal(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        mcp_config::reveal(a);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn mcp_config_open(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        mcp_config::open(a);
        Ok(())
    })
    .await
}

/// 当前可执行文件绝对路径，供手动集成卡的 MCP 配置示例直接填入 `command`（与自动集成写入一致）。
#[tauri::command]
pub async fn mcp_command_path() -> Result<String, String> {
    blocking_command(move || {
        let lang = crate::i18n::Lang::current();
        std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .map_err(|e| {
                crate::i18n::tr(lang, "cmd.locateExeFailed").replace("{e}", &e.to_string())
            })
    })
    .await
}

#[tauri::command]
pub async fn agent_hook_reveal(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        agent_mode::timeout_hook_reveal(a);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agent_hook_open(agent: String) -> Result<(), String> {
    blocking_command(move || {
        let a = parse_agent(&agent)?;
        agent_mode::timeout_hook_open(a);
        Ok(())
    })
    .await
}

// ===== Agent lifecycle tracking hooks =====

use crate::agents::AgentKind;
use crate::integrations::agent_lifecycle;

fn parse_agent_kind(agent: &str) -> Result<AgentKind, String> {
    AgentKind::parse(agent).ok_or_else(|| {
        crate::i18n::tr(crate::i18n::Lang::current(), "cmd.unknownAgent").to_string()
    })
}

#[tauri::command]
pub async fn agent_lifecycle_install(app: AppHandle, agent: String) -> Result<String, String> {
    integration_command(app, move |app| {
        let k = parse_agent_kind(&agent)?;
        let msg = agent_lifecycle::install(k).map_err(|e| e.to_string())?;
        refresh_host_tray(app);
        Ok(msg)
    })
    .await
}

#[tauri::command]
pub async fn agent_lifecycle_uninstall(app: AppHandle, agent: String) -> Result<String, String> {
    integration_command(app, move |app| {
        let k = parse_agent_kind(&agent)?;
        let msg = agent_lifecycle::uninstall(k).map_err(|e| e.to_string())?;
        refresh_host_tray(app);
        Ok(msg)
    })
    .await
}

/// Focus an Agent's terminal, restoring hidden Rex children before activating their block.
#[tauri::command]
pub async fn focus_agent_terminal(
    pid: Option<u32>,
    launch_id: Option<String>,
) -> Result<(), String> {
    crate::integrations::terminal_focus::focus_agent_terminal(pid, launch_id).await
}

/// Mark an agent idle after a missed hook. The daemon publishes the updated snapshot.
#[tauri::command]
pub async fn agent_force_idle(session_id: String) -> Result<(), String> {
    crate::client::send_agent_event(crate::ipc::ClientMsg::AgentForceIdle { session_id })
        .await
        .map_err(|error| error.to_string())
}

// ===== Agent 插话（spec agent-interject）=====

/// 插话窗口初始化负载：主题 + 语言 + 待送达预填全文、条数与附件。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectInit {
    revision: Option<u64>,
    theme: String,
    lang: String,
    /// 待送达全文（预填编辑；空 = 无待送达）。
    text: String,
    /// 待送达条数。
    entries: usize,
    /// Flattened pending attachments. Source files are referenced; clipboard images live in the
    /// same 24-hour request-temp area used by popup answers.
    attachments: Vec<InterjectAttachmentView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectAttachmentView {
    path: String,
    name: String,
    size: u64,
    is_image: bool,
    available: bool,
}

impl From<crate::models::FileAttachment> for InterjectAttachmentView {
    fn from(attachment: crate::models::FileAttachment) -> Self {
        let available = std::path::Path::new(&attachment.path).is_file();
        Self {
            path: attachment.path,
            name: attachment.name,
            size: attachment.size,
            is_image: attachment.is_image,
            available,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectPendingView {
    text: String,
    entries: usize,
    attachments: Vec<InterjectAttachmentView>,
}

async fn prepare_interject_attachments(
    file_paths: Vec<String>,
    pasted_images: Vec<crate::models::ImageAttachment>,
) -> Result<Vec<crate::models::FileAttachment>, String> {
    if pasted_images
        .iter()
        .any(|image| !image.media_type.starts_with("image/"))
    {
        return Err("an interjection clipboard attachment must be an image".to_string());
    }
    let pasted_images = normalize_pasted_image_filenames(pasted_images);
    let lang = crate::i18n::Lang::current();
    tauri::async_runtime::spawn_blocking(move || {
        let mut attachments = crate::cli::file_attachment::resolve(&file_paths, lang)?;
        if !pasted_images.is_empty() {
            let temp_id = format!("interject-{}", uuid::Uuid::new_v4());
            let paths = crate::cli::image_writer::save(&pasted_images, &temp_id, 0, lang)
                .map_err(|error| error.to_string())?;
            attachments.extend(crate::cli::file_attachment::resolve(&paths, lang)?);
        }
        let mut seen = std::collections::HashSet::new();
        attachments.retain(|attachment| seen.insert(attachment.path.clone()));
        Ok(attachments)
    })
    .await
    .map_err(|error| format!("interjection attachment task failed: {error}"))?
}

/// Fetch settings and a one-shot snapshot of editable messages.
#[tauri::command]
pub async fn interject_init(app: AppHandle, session_id: String) -> Result<InterjectInit, String> {
    let label = crate::gui_host::interject_label(&session_id);
    if app.get_webview_window(&label).is_none() {
        return Err("interject window closed".to_string());
    }
    // 现读配置而非 `AppState.config`（同 `todos_init`，避免常驻宿主的过期快照）。
    let config = AppConfig::load_without_secrets();
    let theme = theme_str(config.general.theme);
    let lang = crate::i18n::Lang::resolve(&config.general.language)
        .code()
        .to_string();
    let (text, entries, attachments, revision) = crate::client::interject_init(session_id).await?;
    Ok(InterjectInit {
        revision,
        theme,
        lang,
        text,
        entries,
        attachments: attachments
            .into_iter()
            .map(InterjectAttachmentView::from)
            .collect(),
    })
}

/// Keep the draft open unless the daemon acknowledges delivery or queueing.
#[tauri::command]
pub async fn interject_submit(
    app: AppHandle,
    session_id: String,
    text: String,
    file_paths: Option<Vec<String>>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
    operation_id: Option<String>,
    expected_revision: Option<u64>,
) -> Result<serde_json::Value, String> {
    let attachments = prepare_interject_attachments(
        file_paths.unwrap_or_default(),
        pasted_images.unwrap_or_default(),
    )
    .await?;
    let receipt = crate::client::interject_submit(
        session_id.clone(),
        text,
        attachments,
        operation_id,
        expected_revision,
    )
    .await?;
    if receipt["status"] == "accepted" {
        close_interject_window(&app, &session_id);
    }
    Ok(receipt)
}

#[tauri::command]
pub fn interject_cancel(app: AppHandle, session_id: String) {
    close_interject_window(&app, &session_id);
}

/// Clear all pending interjections. The daemon publishes the updated queue in its next snapshot.
#[tauri::command]
pub async fn interject_clear(session_id: String) -> Result<(), String> {
    crate::client::send_agent_event(crate::ipc::ClientMsg::InterjectClear { session_id })
        .await
        .map_err(|error| error.to_string())
}

// ===== Agent 控制台（spec gui-agent-console）=====

/// 控制台焦点会话（C8）：daemon 对焦点会话按签名推 `agent-detail` 帧；`None`/空串＝取消焦点。
#[tauri::command]
pub fn agents_focus(session_id: Option<String>) {
    crate::app::set_agents_focus(session_id.filter(|s| !s.trim().is_empty()));
}

/// 「去回答」（C7）：请求 daemon 聚焦对应请求的弹窗（托盘「待答」子菜单同款链路，即发即走）。
#[tauri::command]
pub async fn focus_request(request_id: String) -> Result<(), String> {
    crate::client::send_agent_event(crate::ipc::ClientMsg::FocusRequest {
        request_id,
        settings_tab: None,
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn interject_append(
    session_id: String,
    text: String,
    file_paths: Option<Vec<String>>,
    pasted_images: Option<Vec<crate::models::ImageAttachment>>,
    operation_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let attachments = prepare_interject_attachments(
        file_paths.unwrap_or_default(),
        pasted_images.unwrap_or_default(),
    )
    .await?;
    crate::client::interject_append(session_id, text, attachments, operation_id).await
}

/// Retries reuse the same operation ID and materialized attachment paths.
#[tauri::command]
pub async fn agents_message(
    id: String,
    kind: crate::agents::AgentKind,
    session_id: String,
    text: String,
    file_paths: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    let files = prepare_interject_attachments(file_paths.unwrap_or_default(), Vec::new()).await?;
    crate::client::agent_message(crate::agents::control::ConsoleMessage {
        id,
        kind,
        session_id,
        text,
        files,
    })
    .await
}

/// Every session mark, keyed `<agent>:<session id>` (`docs/specs/session-marks.md`). Read from the
/// daemon-owned file directly: the marks are drawn on every list and must not wait for the daemon.
#[tauri::command]
pub async fn session_marks_load(
) -> Result<std::collections::BTreeMap<String, crate::agents::session_marks::StoredMark>, String> {
    tokio::task::spawn_blocking(crate::agents::session_marks::all_stored)
        .await
        .map_err(|error| error.to_string())
}

/// The marks on the sessions of the other paired Macs, by host id and then `<agent>:<session id>`: what each Mac last
/// sent of its own table. Read from the same file as [`session_marks_load`].
#[tauri::command]
pub async fn session_marks_remote_load() -> Result<
    std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, crate::agents::session_marks::StoredMark>,
    >,
    String,
> {
    tokio::task::spawn_blocking(crate::agents::session_marks::all_remote)
        .await
        .map_err(|error| error.to_string())
}

/// The edit as the daemon is asked for it: on this Mac, or, when `host_id` names another paired Mac, on that Mac, which
/// owns the session.
fn session_edit_on(
    op: crate::agents::session_edit::Op,
    host_id: Option<String>,
) -> crate::agents::session_edit::Op {
    match host_id.map(|id| id.trim().to_string()) {
        Some(host_id) if !host_id.is_empty() && host_id != "local" => {
            crate::agents::session_edit::Op::OnMac {
                host_id,
                edit: Box::new(op),
            }
        }
        _ => op,
    }
}

/// Put a mark on a session, or take it off (`mark` absent). The daemon validates and stores it; for a session of another
/// paired Mac (`host_id`) that Mac does.
#[tauri::command]
pub async fn session_edit_mark(
    agent: crate::agents::AgentKind,
    session_id: String,
    mark: Option<crate::agents::session_marks::Mark>,
    host_id: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(session_edit_on(
        crate::agents::session_edit::Op::SetMark {
            agent,
            session_id,
            mark,
        },
        host_id,
    ))
    .await
}

#[tauri::command]
pub async fn collab_detach_session(
    agent: crate::agents::AgentKind,
    session_id: String,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(crate::agents::session_edit::Op::DetachSession {
        agent,
        session_id,
    })
    .await
}

#[tauri::command]
pub async fn collab_close_session(
    agent: crate::agents::AgentKind,
    session_id: String,
    force: Option<bool>,
    expected_process_gen: Option<u64>,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(crate::agents::session_edit::Op::CloseSession {
        agent,
        session_id,
        force: force.unwrap_or(false),
        expected_process_gen,
    })
    .await
}

#[tauri::command]
pub async fn collab_adopt_session(
    target_agent: crate::agents::AgentKind,
    target_session_id: String,
    supervisor_agent: crate::agents::AgentKind,
    supervisor_session_id: String,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(crate::agents::session_edit::Op::AdoptSession {
        target_agent,
        target_session_id,
        supervisor_agent,
        supervisor_session_id,
    })
    .await
}

#[tauri::command]
pub async fn collab_promote_supervised_request(
    request_id: String,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(crate::agents::session_edit::Op::PromoteSupervisedRequest {
        request_id,
    })
    .await
}

#[tauri::command]
pub async fn collab_read_supervisor_inbox(
    agent: crate::agents::AgentKind,
    session_id: String,
) -> Result<Vec<serde_json::Value>, String> {
    let mut result =
        crate::client::session_edit(crate::agents::session_edit::Op::ReadSupervisorInbox {
            agent,
            session_id,
        })
        .await?;
    result
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
        .map(std::mem::take)
        .ok_or_else(|| "Missing supervisor inbox items".to_string())
}

/// Whether the person chose this session's title in AskHuman (the Agent's own naming of it is
/// refused then). Read from the title store directly; the editor words its hint from it.
#[tauri::command]
pub async fn session_title_pinned(
    agent: crate::agents::AgentKind,
    session_id: String,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        crate::agents::session_titles::is_pinned(agent, &session_id)
    })
    .await
    .map_err(|error| error.to_string())
}

/// Give a session the title the person typed. The daemon pins it, shows it everywhere in
/// AskHuman and carries it to the Agent's terminal and interface; the answer says how far each
/// layer got.
#[tauri::command]
pub async fn session_edit_title(
    agent: crate::agents::AgentKind,
    session_id: String,
    title: String,
    host_id: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::client::session_edit(session_edit_on(
        crate::agents::session_edit::Op::SetTitle {
            agent,
            session_id,
            title,
        },
        host_id,
    ))
    .await
}

/// 待送达气泡内容查询（C3）：返回全文、条数与附件；daemon 未运行 → 空状态。
#[tauri::command]
pub async fn interject_peek(session_id: String) -> Result<InterjectPendingView, String> {
    let (text, entries, attachments) = crate::client::interject_peek(session_id).await;
    Ok(InterjectPendingView {
        text,
        entries,
        attachments: attachments
            .into_iter()
            .map(InterjectAttachmentView::from)
            .collect(),
    })
}

/// 控制台 git 调用闸门（C16）：同一时刻只跑一个 git 任务；抢不到锁（上次未返回）直接
/// 返回 busy 由前端跳过本次刷新，另有 10s 硬超时兜底慢仓库。
fn diff_gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    GATE.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn run_git_bounded<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let Ok(_guard) =
        tokio::time::timeout(std::time::Duration::from_millis(200), diff_gate().lock()).await
    else {
        return Err("busy".to_string());
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::task::spawn_blocking(f),
    )
    .await
    .map_err(|_| "git timeout".to_string())?
    .map_err(|e| e.to_string())?
}

/// 项目未暂存变更统计（C15 第一级）：状态条数据。`project` 为任意项目内目录（映射 git 根）。
#[tauri::command]
pub async fn console_diff_stat(project: String) -> Result<serde_json::Value, String> {
    run_git_bounded(move || {
        let root = crate::gitutil::find_git_root(std::path::Path::new(&project))
            .ok_or_else(|| "not a git repository".to_string())?;
        let files = crate::gitutil::diff_stat(&root)?;
        Ok(serde_json::json!({
            "root": root.to_string_lossy(),
            "files": files,
        }))
    })
    .await
}

/// 单文件 hunk 视图（C15 第二级，展开时才调）。`path` 应来自 `console_diff_stat` 输出。
#[tauri::command]
pub async fn console_diff_file(project: String, path: String) -> Result<serde_json::Value, String> {
    run_git_bounded(move || {
        use crate::gitutil::{FileChangeKind, LineKind};
        let root = crate::gitutil::find_git_root(std::path::Path::new(&project))
            .ok_or_else(|| "not a git repository".to_string())?;
        let f = crate::gitutil::diff_file(&root, &path)?;
        let lines: Vec<serde_json::Value> = f
            .lines
            .iter()
            .map(|l| {
                serde_json::json!({
                    "kind": match l.kind {
                        LineKind::Insert => "add",
                        LineKind::Delete => "del",
                        LineKind::Header => "header",
                        LineKind::Equal => "context",
                    },
                    "text": l.text,
                })
            })
            .collect();
        Ok(serde_json::json!({
            "path": f.path,
            "kind": match f.kind {
                FileChangeKind::Untracked => "A",
                FileChangeKind::Deleted => "D",
                FileChangeKind::Binary => "B",
                FileChangeKind::Modified => "M",
            },
            "skipped": f.skipped,
            "skipReason": f.skip_reason,
            "lines": lines,
        }))
    })
    .await
}

/// 暂存指定路径（C15）：单文件与「全部暂存」共用（后者传全量路径）。返回实际暂存数。
#[tauri::command]
pub async fn console_stage(project: String, paths: Vec<String>) -> Result<usize, String> {
    run_git_bounded(move || {
        let root = crate::gitutil::find_git_root(std::path::Path::new(&project))
            .ok_or_else(|| "not a git repository".to_string())?;
        let r = crate::gitutil::stage_paths(&root, &paths)?;
        Ok(r.paths.len())
    })
    .await
}

/// 完整会话分页缓存：`(kind, session) → (transcript mtime, 解析结果)`。mtime 变即重解析
/// （解析受 `MAX_READ_BYTES` 上限保护，重解析成本有界）。
type TxCache = std::collections::HashMap<
    (String, String),
    (
        std::time::SystemTime,
        std::sync::Arc<crate::agents::transcript_full::TranscriptDoc>,
    ),
>;

fn tx_cache() -> &'static std::sync::Mutex<TxCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<TxCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 控制台完整会话分页（C14）：`before` 为事件绝对下标游标（None＝末尾），返回
/// `[max(0, before-limit), before)` 窗口 + 总数与截断标志；每页默认 200 条。
#[tauri::command]
pub async fn console_transcript(
    kind: String,
    session_id: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    use crate::agents::transcript_full;
    let agent = crate::agents::AgentKind::parse(&kind).ok_or("unknown agent kind")?;
    let limit = limit.unwrap_or(200).clamp(1, 500);
    tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
        let mtime = transcript_full::transcript_mtime(agent, &session_id)
            .ok_or_else(|| "transcript not found".to_string())?;
        let key = (kind.clone(), session_id.clone());
        let cached = {
            let cache = tx_cache().lock().unwrap();
            cache
                .get(&key)
                .filter(|(t, _)| *t == mtime)
                .map(|(_, doc)| doc.clone())
        };
        let doc = match cached {
            Some(doc) => doc,
            None => {
                let doc = std::sync::Arc::new(transcript_full::load_events(agent, &session_id)?);
                let mut cache = tx_cache().lock().unwrap();
                // 缓存有界：超过 8 个会话时整体清空（控制台常用 1–2 个，简单粗暴即可）。
                if cache.len() >= 8 {
                    cache.clear();
                }
                cache.insert(key, (mtime, doc.clone()));
                doc
            }
        };
        let total = doc.events.len();
        let end = before.unwrap_or(total).min(total);
        let start = end.saturating_sub(limit);
        let events: Vec<serde_json::Value> = doc.events[start..end]
            .iter()
            .map(transcript_full::event_json)
            .collect();
        Ok(serde_json::json!({
            "events": events,
            "start": start,
            "total": total,
            "truncatedHead": doc.truncated_head,
            "partial": doc.partial,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 关闭某 session 的插话窗口（提交/取消后收尾）。窗口不存在时静默。
fn close_interject_window(app: &AppHandle, session_id: &str) {
    let label = crate::gui_host::interject_label(session_id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.close();
    }
}

/// 生命周期 hook 装/卸后刷新托盘菜单，使「Agent 状态」入口随之显隐。仅在统一 GUI 宿主进程内
/// （持有 `HostState`）实际生效；其它进程自动 no-op。
fn refresh_host_tray(app: &AppHandle) {
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || crate::app::gui_host::refresh_tray(&app2));
}

// ===== Telegram 测试连接 =====

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramTestArgs {
    pub bot_token: String,
    pub chat_id: String,
    pub api_base_url: String,
}

#[tauri::command]
pub async fn telegram_test(args: TelegramTestArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    let bot_token = fallback_secret(&args.bot_token, |c| c.channels.telegram.bot_token.clone());
    let client = TelegramClient::new(bot_token, args.chat_id, args.api_base_url)
        .map_err(|e| e.localized(lang))?;
    client
        .test_connection(lang)
        .await
        .map_err(|e| e.localized(lang))
}

// ===== iOS channel =====

/// Pairing, device list and the other management operations: the gateway lives in the daemon.
#[tauri::command]
pub async fn ios_op(op: crate::ipc::IosOp) -> Result<crate::ipc::IosResult, String> {
    crate::client::ios_op(op).await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct IosTestArgs {
    #[serde(default)]
    pub mode: crate::config::IosTransportMode,
    #[serde(default)]
    pub direct_host: String,
    #[serde(default)]
    pub direct_port: u16,
    pub host: String,
    pub port: u16,
    pub ws_port: u16,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub insecure_local: bool,
    /// Push relay address of the form; empty means the built-in public relay (and skips the relay
    /// check in a build that has none).
    #[serde(default)]
    pub relay_url: String,
}

/// The public push relay built into this build; empty when it has none. The settings page offers
/// "use the public relay" only when there is one.
#[tauri::command]
pub fn ios_default_relay_url() -> String {
    crate::config::IOS_DEFAULT_RELAY_URL.trim().to_string()
}

/// What "test connection" found when it worked: what works, plus things that work but deserve a look
/// (they never block saving or pairing).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IosTestResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apns: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fcm: Option<bool>,
    pub message: String,
    pub warnings: Vec<String>,
}

/// The plain-text form the command line prints: the message, then one line per warning.
fn with_warning_lines(lang: crate::i18n::Lang, message: &str, warnings: &[String]) -> String {
    let label = crate::i18n::tr(lang, "cmd.iosWarningLabel");
    let mut text = message.to_string();
    for warning in warnings {
        text.push_str(&format!("\n{label} {warning}"));
    }
    text
}

impl IosTestResult {
    pub fn to_plain_text(&self, lang: crate::i18n::Lang) -> String {
        let mut message = self.message.clone();
        if let (Some(apns), Some(fcm)) = (self.apns, self.fcm) {
            let status = |enabled| if enabled { "✓" } else { "–" };
            message.push_str(&format!(" (APNs {} · FCM {})", status(apns), status(fcm)));
        }
        with_warning_lines(lang, &message, &self.warnings)
    }
}

/// Why "test connection" failed. `kind` lets the settings page add a hint that fits the broker
/// service; `message` is complete on its own (and is all the command line shows).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IosTestError {
    pub message: String,
    /// `input` (a field is missing or malformed), `rejected` (the login was refused), `noEcho`
    /// (logged in, but the access rules swallowed the test message), `timeout`, `relay` (the
    /// broker works, the push relay does not) or `other`.
    pub kind: &'static str,
    /// Findings from before the failure: the broker is checked first, so a relay failure still
    /// carries what the broker check found.
    pub warnings: Vec<String>,
}

impl IosTestError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            warnings: Vec::new(),
        }
    }

    fn with_warnings(mut self, warnings: Vec<String>) -> Self {
        self.warnings = warnings;
        self
    }

    pub fn to_plain_text(&self, lang: crate::i18n::Lang) -> String {
        with_warning_lines(lang, &self.message, &self.warnings)
    }
}

fn describe_probe_error(
    lang: crate::i18n::Lang,
    error: crate::ios::transport::ProbeError,
) -> IosTestError {
    use crate::ios::transport::ProbeError;
    let tr = |key: &'static str| crate::i18n::tr(lang, key);
    match error {
        ProbeError::Rejected { reason } => IosTestError::new(
            "rejected",
            tr("cmd.iosProbeRejected").replace("{reason}", &reason),
        ),
        ProbeError::NoEcho { via } => {
            IosTestError::new("noEcho", tr("cmd.iosProbeNoEcho").replace("{via}", &via))
        }
        ProbeError::TimedOut { last_error } if last_error.is_empty() => {
            IosTestError::new("timeout", tr("cmd.iosProbeTimedOut"))
        }
        ProbeError::TimedOut { last_error } => IosTestError::new(
            "timeout",
            tr("cmd.iosProbeTimedOutWith").replace("{error}", &last_error),
        ),
        ProbeError::Failed { reason } => IosTestError::new(
            "other",
            tr("cmd.iosProbeFailed").replace("{reason}", &reason),
        ),
    }
}

/// Checks the selected transport and push relay before saving the form.
#[tauri::command]
pub async fn ios_test(args: IosTestArgs) -> Result<IosTestResult, IosTestError> {
    let lang = crate::i18n::Lang::current();
    if args.mode.is_direct() {
        return test_direct(args, lang).await;
    }
    if args.host.trim().is_empty()
        || args.username.trim().is_empty()
        || (args.port == 0 && args.ws_port == 0)
    {
        return Err(IosTestError::new(
            "input",
            crate::i18n::tr(lang, "cmd.iosFillBroker"),
        ));
    }
    if !crate::ios::wire::is_valid_broker_user(args.username.trim()) {
        return Err(IosTestError::new(
            "input",
            crate::i18n::tr(lang, "cmd.iosBadUser"),
        ));
    }
    let password = fallback_secret(&args.password, |c| c.channels.ios.password.clone());
    let report = crate::ios::transport::probe(
        crate::ios::transport::ConnectParams {
            host: args.host.trim().to_string(),
            tls_port: args.port,
            wss_port: args.ws_port,
            username: args.username.trim().to_string(),
            password,
            client_id: String::new(),
            will: crate::ios::transport::Will {
                topic: String::new(),
                payload: Vec::new(),
                retain: false,
            },
            prefer: None,
            insecure_local: args.insecure_local,
        },
        std::time::Duration::from_secs(20),
    )
    .await
    .map_err(|error| describe_probe_error(lang, error))?;
    let broker = crate::i18n::tr(lang, "cmd.iosTestOk")
        .replace("{via}", &report.via)
        .replace("{ms}", &report.elapsed_ms.to_string());
    // The account reaches past its own namespace: a warning, never an error (the setup works).
    let mut warnings = Vec::new();
    if report.isolation == crate::ios::transport::Isolation::Leaks {
        warnings.push(crate::i18n::tr(lang, "cmd.iosIsolationLeak").to_string());
    }
    probe_relay(lang, &args.relay_url, args.mode, broker, warnings).await
}

async fn probe_relay(
    lang: crate::i18n::Lang,
    url: &str,
    mode: crate::config::IosTransportMode,
    message: String,
    warnings: Vec<String>,
) -> Result<IosTestResult, IosTestError> {
    let tr = |key| crate::i18n::tr(lang, key);
    let mut result = IosTestResult {
        apns: None,
        fcm: None,
        message,
        warnings,
    };
    let relay_url = crate::config::effective_relay_url(url);
    if relay_url.is_empty() {
        result
            .message
            .push_str(&format!(" {}", tr("cmd.iosRelayNone")));
        return Ok(result);
    }
    match crate::ios::push::check_health(&relay_url).await {
        Ok(health) => {
            result.apns = Some(health.apns);
            result.fcm = Some(health.fcm);
            let ms = health.elapsed_ms.to_string();
            if mode.is_direct() && !health.apns {
                result
                    .warnings
                    .push(tr("cmd.iosDirectNoApns").replace("{ms}", &ms));
            } else {
                let relay = if health.apns || health.fcm {
                    tr("cmd.iosRelayOk").replace("{ms}", &ms)
                } else {
                    format!("MQTT ✓ · HTTP {ms} ms")
                };
                result.message.push_str(&format!(" {relay}"));
            }
        }
        Err(error) if mode.is_direct() => {
            result
                .warnings
                .push(tr("cmd.iosDirectRelayFailed").replace("{error}", &error));
        }
        Err(error) => {
            return Err(IosTestError::new(
                "relay",
                tr("cmd.iosRelayFailed").replace("{error}", &error),
            )
            .with_warnings(result.warnings));
        }
    }
    Ok(result)
}

#[test]
fn ios_direct_host_accepts_only_bare_endpoints() {
    for host in [
        "",
        "mac.example",
        "vpn-1.example",
        "192.0.2.1",
        "2001:db8::1",
        "fd00::1",
    ] {
        assert!(valid_direct_host(host, false));
    }
    for host in ["127.0.0.1", "127.1.2.3", "::1", "::ffff:127.0.0.1"] {
        assert!(!valid_direct_host(host, false));
        assert!(valid_direct_host(host, true));
    }
    for host in [
        "0.0.0.0",
        "224.0.0.1",
        "239.255.255.255",
        "::",
        "ff00::1",
        "::ffff:224.0.0.1",
    ] {
        assert!(!valid_direct_host(host, false));
        assert!(!valid_direct_host(host, true));
    }
    for host in [
        " mac",
        "mac host",
        "https://mac",
        "mac/path",
        "mac:123",
        "mac?",
        "bad..host",
        "127.1",
        "999.0.0.1",
        "127.0.0.1.",
    ] {
        assert!(!valid_direct_host(host, false));
    }
}

fn valid_direct_host(host: &str, insecure_local: bool) -> bool {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let ip = ip.to_canonical();
        return !ip.is_unspecified() && !ip.is_multicast() && (insecure_local || !ip.is_loopback());
    }
    host.is_empty()
        || (host.len() <= 253
            && host.bytes().any(|b| b.is_ascii_alphabetic())
            && host
                .strip_suffix('.')
                .unwrap_or(host)
                .split('.')
                .all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }))
}

async fn test_direct(
    args: IosTestArgs,
    lang: crate::i18n::Lang,
) -> Result<IosTestResult, IosTestError> {
    use crate::ios::gateway::local_transfer::{addresses, bind_direct_port};
    use crate::ipc::{IosOp, IosResult};
    let tr = |key| crate::i18n::tr(lang, key);
    if !valid_direct_host(&args.direct_host, args.insecure_local) {
        return Err(IosTestError::new("input", tr("cmd.iosDirectInvalid")));
    }
    let target = crate::config::IosChannelConfig {
        direct_port: args.direct_port,
        ..Default::default()
    }
    .effective_direct_port();
    let live = match crate::client::ios_op_if_running(IosOp::State).await {
        Ok(Some(IosResult::State { state: Some(state) })) => state
            .direct_port
            .filter(|&port| {
                port == target
                    || AppConfig::load_without_secrets()
                        .channels
                        .ios
                        .effective_direct_port()
                        == target
            })
            .map(|port| (port, state.direct_hosts, state.bonjour)),
        _ => None,
    };
    let (port, mut hosts, bonjour) = if let Some(live) = live {
        live
    } else {
        let bind_error = |e: std::io::Error| {
            IosTestError::new(
                "other",
                tr("cmd.iosDirectFailed").replace("{error}", &e.to_string()),
            )
        };
        let listener = bind_direct_port(target).await.map_err(bind_error)?;
        let addr = listener.local_addr().map_err(bind_error)?;
        let bonjour =
            crate::ios::bonjour::BonjourGuard::register(&crate::ios::crypto::new_id(), addr.port())
                .is_some();
        (addr.port(), addresses(addr.is_ipv6()), bonjour)
    };
    if !args.direct_host.is_empty() {
        hosts.insert(0, args.direct_host);
    }
    let mut warnings = Vec::new();
    if hosts.is_empty() {
        warnings.push(tr("cmd.iosDirectNoHosts").into());
    }
    let message = tr("cmd.iosDirectOk")
        .replace("{target}", &target.to_string())
        .replace("{port}", &port.to_string())
        .replace("{hosts}", &hosts.join(", "))
        .replace(
            "{bonjour}",
            tr(if bonjour {
                "cmd.iosDirectAvailable"
            } else {
                "cmd.iosDirectUnavailable"
            }),
        );
    probe_relay(lang, &args.relay_url, args.mode, message, warnings).await
}

/// Broker settings as pasteable `ahconn1.` text (includes the broker password).
#[tauri::command]
pub async fn ios_connection_export() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let config = AppConfig::load();
        let ios = &config.channels.ios;
        if ios.host.trim().is_empty() || ios.username.trim().is_empty() {
            return Err(
                crate::i18n::tr(crate::i18n::Lang::current(), "cmd.iosFillBroker").to_string(),
            );
        }
        Ok(crate::ios::connstr::Connection::from_config(ios).encode())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IosConnectionFields {
    pub host: String,
    pub port: u16,
    pub ws_port: u16,
    pub username: String,
    pub password: String,
    pub relay_url: String,
}

/// Parses pasted `ahconn1.` text into form fields (nothing is saved).
#[tauri::command]
pub fn ios_connection_import(text: String) -> Result<IosConnectionFields, String> {
    let connection = crate::ios::connstr::Connection::decode(&text)?;
    if connection.port == 0 && connection.ws_port == 0 {
        return Err("at least one of port or wsPort must be non-zero".to_string());
    }
    Ok(IosConnectionFields {
        host: connection.host,
        port: connection.port,
        ws_port: connection.ws_port,
        username: connection.username,
        password: connection.password,
        relay_url: connection.relay_url,
    })
}

/// SVG of a QR code carrying `text` (the pairing code).
#[tauri::command]
pub fn ios_pair_qr(text: String) -> Result<String, String> {
    crate::ios::qr::svg(&text)
}

// ===== 钉钉测试连接 / userId 自动识别 =====

use crate::config::DingTalkChannelConfig;
use crate::dingtalk::client::DingTalkClient;
use crate::dingtalk::stream::{StreamConn, StreamEvent, TOPIC_BOT_MESSAGE};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DingTalkTestArgs {
    pub client_id: String,
    pub client_secret: String,
    pub user_id: String,
}

/// 测试连接：换 token（校验 ClientId/Secret）+ 向 userId 单聊发一条测试消息。
#[tauri::command]
pub async fn dingtalk_test(args: DingTalkTestArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    if args.user_id.trim().is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillUserId").to_string());
    }
    let client_secret = fallback_secret(&args.client_secret, |c| {
        c.channels.dingding.client_secret.clone()
    });
    let cfg = DingTalkChannelConfig {
        enabled: true,
        client_id: args.client_id,
        client_secret,
        user_id: args.user_id,
        card_template_id: String::new(),
        ..Default::default()
    };
    let client = DingTalkClient::new(&cfg).map_err(|e| e.localized(lang))?;
    client
        .send_oto_text(crate::i18n::tr(lang, "cmd.ddTestRemote"))
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(crate::i18n::tr(lang, "cmd.ddTestSent").to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DingTalkDetectArgs {
    pub client_id: String,
    pub client_secret: String,
}

/// 自动识别准备：校验 ClientId/Secret（换 token），通过后返回供用户私聊发送的 4 位识别码。
/// 校验不通过则返回中文错误（前端据此不展示识别码、不进入等待）。
#[tauri::command]
pub async fn dingtalk_detect_prepare(args: DingTalkDetectArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    let client_id = args.client_id.trim();
    let secret = fallback_secret(&args.client_secret, |c| {
        c.channels.dingding.client_secret.clone()
    });
    let client_secret = secret.trim();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillClientIdSecret").to_string());
    }
    let http = reqwest::Client::new();
    crate::dingtalk::token::get_token(&http, client_id, client_secret)
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(gen_detect_code())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DingTalkWaitArgs {
    pub client_id: String,
    pub client_secret: String,
    pub code: String,
}

/// 自动识别等待：开 Stream（bot 消息 topic），等到内容等于识别码的单聊消息，返回其 senderStaffId。
/// 120 秒超时报错。
#[tauri::command]
pub async fn dingtalk_detect_wait(args: DingTalkWaitArgs) -> Result<String, String> {
    use std::time::Duration;
    let lang = crate::i18n::Lang::current();
    let client_id = args.client_id.trim().to_string();
    let secret = fallback_secret(&args.client_secret, |c| {
        c.channels.dingding.client_secret.clone()
    });
    let client_secret = secret.trim().to_string();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillClientIdSecret").to_string());
    }
    let code = args.code.trim().to_string();
    if code.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.detectCodeInvalid").to_string());
    }

    detect_with_cancel(lang, async move {
        // Q6：经 Daemon 长连接识别（避免与 Daemon 单连接冲突）。Daemon 接管即用其结果；
        // 接不通 Daemon 才回退进程内临时连接。
        {
            let req = crate::ipc::DetectRequest {
                kind: "dingtalk".to_string(),
                app_key: client_id.clone(),
                app_secret: client_secret.clone(),
                base_url: String::new(),
                code: code.clone(),
                lang: lang.code().to_string(),
            };
            if let Some(result) = crate::client::request_detect(req).await {
                return result;
            }
        }

        let http = reqwest::Client::new();
        let mut stream =
            StreamConn::connect(http, &client_id, &client_secret, &[TOPIC_BOT_MESSAGE])
                .await
                .map_err(|e| e.localized(lang))?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string());
            }
            match tokio::time::timeout(remaining, stream.recv()).await {
                Ok(Some(StreamEvent::BotMessage(data))) => {
                    let content = data
                        .get("text")
                        .and_then(|t| t.get("content"))
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .trim();
                    if content == code {
                        if let Some(sender) = data.get("senderStaffId").and_then(|v| v.as_str()) {
                            return Ok(sender.to_string());
                        }
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => return Err(crate::i18n::tr(lang, "cmd.streamDisconnected").to_string()),
                Err(_) => return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string()),
            }
        }
    })
    .await
}

// ===== 飞书测试连接 / open_id 自动识别 =====

use crate::config::FeishuChannelConfig;
use crate::feishu::client::FeishuClient;
use crate::feishu::ws::{FeishuWs, WsEvent};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeishuTestArgs {
    pub app_id: String,
    pub app_secret: String,
    pub open_id: String,
    pub base_url: String,
}

/// 测试连接：换 token（校验 AppId/Secret）+ 向 open_id 单聊发一条测试消息。
#[tauri::command]
pub async fn feishu_test(args: FeishuTestArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    if args.open_id.trim().is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillOpenId").to_string());
    }
    let app_secret = fallback_secret(&args.app_secret, |c| c.channels.feishu.app_secret.clone());
    let cfg = FeishuChannelConfig {
        enabled: true,
        app_id: args.app_id,
        app_secret,
        open_id: args.open_id,
        base_url: args.base_url,
    };
    let client = FeishuClient::new(&cfg).map_err(|e| e.localized(lang))?;
    client
        .send_text(crate::i18n::tr(lang, "cmd.fsTestRemote"))
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(crate::i18n::tr(lang, "cmd.fsTestSent").to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeishuDetectArgs {
    pub app_id: String,
    pub app_secret: String,
    pub base_url: String,
}

/// 自动识别准备：校验 AppId/Secret（换 token），通过后返回供用户私聊发送的 4 位识别码。
#[tauri::command]
pub async fn feishu_detect_prepare(args: FeishuDetectArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    let app_id = args.app_id.trim();
    let secret = fallback_secret(&args.app_secret, |c| c.channels.feishu.app_secret.clone());
    let app_secret = secret.trim();
    if app_id.is_empty() || app_secret.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillAppIdSecret").to_string());
    }
    let base_url = effective_feishu_base(&args.base_url);
    let http = reqwest::Client::new();
    crate::feishu::token::get_token(&http, &base_url, app_id, app_secret)
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(gen_detect_code())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeishuWaitArgs {
    pub app_id: String,
    pub app_secret: String,
    pub base_url: String,
    pub code: String,
}

/// 自动识别等待：开长连接，等到内容等于识别码的单聊消息，返回发送者 open_id。120 秒超时报错。
#[tauri::command]
pub async fn feishu_detect_wait(args: FeishuWaitArgs) -> Result<String, String> {
    use std::time::Duration;
    let lang = crate::i18n::Lang::current();
    let app_id = args.app_id.trim().to_string();
    let secret = fallback_secret(&args.app_secret, |c| c.channels.feishu.app_secret.clone());
    let app_secret = secret.trim().to_string();
    if app_id.is_empty() || app_secret.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillAppIdSecret").to_string());
    }
    let code = args.code.trim().to_string();
    if code.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.detectCodeInvalid").to_string());
    }
    let base_url = effective_feishu_base(&args.base_url);

    detect_with_cancel(lang, async move {
        // Q6：经 Daemon 长连接识别（见钉钉同段说明）。
        {
            let req = crate::ipc::DetectRequest {
                kind: "feishu".to_string(),
                app_key: app_id.clone(),
                app_secret: app_secret.clone(),
                base_url: base_url.clone(),
                code: code.clone(),
                lang: lang.code().to_string(),
            };
            if let Some(result) = crate::client::request_detect(req).await {
                return result;
            }
        }

        let http = reqwest::Client::new();
        let mut ws = FeishuWs::connect(http, &base_url, &app_id, &app_secret)
            .await
            .map_err(|e| e.localized(lang))?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string());
            }
            match tokio::time::timeout(remaining, ws.recv()).await {
                Ok(Some(WsEvent::Message(event))) => {
                    if let Some((open_id, text)) = feishu_text_and_sender(&event) {
                        if text.trim() == code {
                            return Ok(open_id);
                        }
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => return Err(crate::i18n::tr(lang, "cmd.streamDisconnected").to_string()),
                Err(_) => return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string()),
            }
        }
    })
    .await
}

/// base_url 缺省回退飞书国内。
fn effective_feishu_base(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    if b.is_empty() {
        "https://open.feishu.cn".to_string()
    } else {
        b.to_string()
    }
}

/// 从 im.message.receive_v1 的 event 取 (发送者 open_id, 文本内容)。非文本消息返回 None。
fn feishu_text_and_sender(event: &serde_json::Value) -> Option<(String, String)> {
    let open_id = event
        .get("sender")
        .and_then(|s| s.get("sender_id"))
        .and_then(|i| i.get("open_id"))
        .and_then(|v| v.as_str())?
        .to_string();
    let message = event.get("message")?;
    if message.get("message_type").and_then(|v| v.as_str()) != Some("text") {
        return None;
    }
    let content_str = message
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("{}");
    let content: serde_json::Value = serde_json::from_str(content_str).ok()?;
    let text = content.get("text").and_then(|v| v.as_str())?.to_string();
    Some((open_id, text))
}

// ===== Slack 测试连接 / userId 自动识别 =====

use crate::config::SlackChannelConfig;
use crate::slack::client::SlackClient;
use crate::slack::ws::{self as slack_ws, SlackWs, WsEvent as SlackWsEvent};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackTestArgs {
    pub bot_token: String,
    pub app_token: String,
    pub user_id: String,
}

/// 测试连接：校验 Bot Token（auth.test + 向 userId 发测试 DM）+ 校验 App Token（apps.connections.open）。
#[tauri::command]
pub async fn slack_test(args: SlackTestArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    if args.user_id.trim().is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillUserId").to_string());
    }
    let bot_token = fallback_secret(&args.bot_token, |c| c.channels.slack.bot_token.clone());
    let app_token = fallback_secret(&args.app_token, |c| c.channels.slack.app_token.clone());
    let cfg = SlackChannelConfig {
        enabled: true,
        bot_token,
        app_token,
        user_id: args.user_id,
    };
    let client = SlackClient::new(&cfg).map_err(|e| e.localized(lang))?;
    // Bot Token：auth.test + 解析 DM + 发测试消息。
    client.auth_test().await.map_err(|e| e.localized(lang))?;
    let dm = client.open_dm().await.map_err(|e| e.localized(lang))?;
    client
        .post_text(&dm, crate::i18n::tr(lang, "cmd.slTestRemote"))
        .await
        .map_err(|e| e.localized(lang))?;
    // App Token：能拿到 wss 即通过（不保持长连）。
    slack_ws::open_socket_url(client.http(), client.app_token())
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(crate::i18n::tr(lang, "cmd.slTestSent").to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackDetectArgs {
    pub bot_token: String,
    pub app_token: String,
}

/// 自动识别准备：校验双 token（App Token 能开 Socket Mode）后返回供用户私聊发送的 4 位识别码。
#[tauri::command]
pub async fn slack_detect_prepare(args: SlackDetectArgs) -> Result<String, String> {
    let lang = crate::i18n::Lang::current();
    let bot_token = fallback_secret(&args.bot_token, |c| c.channels.slack.bot_token.clone());
    let app_token = fallback_secret(&args.app_token, |c| c.channels.slack.app_token.clone());
    if bot_token.trim().is_empty() || app_token.trim().is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillSlackTokens").to_string());
    }
    let http = reqwest::Client::new();
    slack_ws::open_socket_url(&http, app_token.trim())
        .await
        .map_err(|e| e.localized(lang))?;
    Ok(gen_detect_code())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackWaitArgs {
    pub bot_token: String,
    pub app_token: String,
    pub code: String,
}

/// 自动识别等待：开 Socket Mode，等到 DM 文本内容等于识别码的消息，返回发送者 user id。120 秒超时报错。
#[tauri::command]
pub async fn slack_detect_wait(args: SlackWaitArgs) -> Result<String, String> {
    use std::time::Duration;
    let lang = crate::i18n::Lang::current();
    let bot_token = fallback_secret(&args.bot_token, |c| c.channels.slack.bot_token.clone());
    let app_token = fallback_secret(&args.app_token, |c| c.channels.slack.app_token.clone());
    if bot_token.trim().is_empty() || app_token.trim().is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.fillSlackTokens").to_string());
    }
    let code = args.code.trim().to_string();
    if code.is_empty() {
        return Err(crate::i18n::tr(lang, "cmd.detectCodeInvalid").to_string());
    }

    detect_with_cancel(lang, async move {
        // Q6：经 Daemon 长连接识别（见钉钉/飞书同段说明）。app_key=App Token（Socket 复用键），
        // app_secret=Bot Token（建连时校验齐全）。
        {
            let req = crate::ipc::DetectRequest {
                kind: "slack".to_string(),
                app_key: app_token.trim().to_string(),
                app_secret: bot_token.trim().to_string(),
                base_url: String::new(),
                code: code.clone(),
                lang: lang.code().to_string(),
            };
            if let Some(result) = crate::client::request_detect(req).await {
                return result;
            }
        }

        let http = reqwest::Client::new();
        let mut ws = SlackWs::connect(http, app_token.trim())
            .await
            .map_err(|e| e.localized(lang))?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string());
            }
            match tokio::time::timeout(remaining, ws.recv()).await {
                Ok(Some(SlackWsEvent::Message(event))) => {
                    if let Some((user, text)) = slack_text_and_sender(&event) {
                        if text.trim() == code {
                            return Ok(user);
                        }
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => return Err(crate::i18n::tr(lang, "cmd.streamDisconnected").to_string()),
                Err(_) => return Err(crate::i18n::tr(lang, "cmd.detectTimeout").to_string()),
            }
        }
    })
    .await
}

/// 从 Slack message 事件取 (发送者 user id, 文本内容)。无文本返回 None。
fn slack_text_and_sender(event: &serde_json::Value) -> Option<(String, String)> {
    let user = event.get("user").and_then(|v| v.as_str())?.to_string();
    let text = event.get("text").and_then(|v| v.as_str())?.to_string();
    Some((user, text))
}

// ===== 自动识别「取消」支持（三家共用） =====
//
// 识别的「等待」步骤最多阻塞 120s。UI 加了「取消」按钮，但 Tauri 命令本身不可中断，所以这里
// 用一个进程内取消信号：每次 `*_detect_wait` 注册一个新 `Notify`，命令体经 `detect_with_cancel`
// 与 `notified()` 竞速；`detect_cancel` 命令置位即让等待提前返回并 **drop 掉等待 future**——
// 对走 daemon 的路径这会关掉到 daemon 的连接（daemon 侧 `handle_detect` 随之中止并释放临时长连接），
// 对进程内回退路径则直接 drop 临时 WS。UI 同一时刻只有一个识别在跑，故全局单槽即可。

static DETECT_CANCEL: std::sync::OnceLock<
    std::sync::Mutex<Option<std::sync::Arc<tokio::sync::Notify>>>,
> = std::sync::OnceLock::new();

fn detect_cancel_slot() -> &'static std::sync::Mutex<Option<std::sync::Arc<tokio::sync::Notify>>> {
    DETECT_CANCEL.get_or_init(|| std::sync::Mutex::new(None))
}

/// 为当前识别注册一个新的取消令牌（替换任何旧令牌）。
fn detect_cancel_register() -> std::sync::Arc<tokio::sync::Notify> {
    let token = std::sync::Arc::new(tokio::sync::Notify::new());
    *detect_cancel_slot().lock().unwrap() = Some(token.clone());
    token
}

/// 身份安全地清槽：仅当槽里仍是本次令牌时才清（避免误清后一次识别的令牌）。
fn detect_cancel_clear(token: &std::sync::Arc<tokio::sync::Notify>) {
    let mut guard = detect_cancel_slot().lock().unwrap();
    if matches!(guard.as_ref(), Some(cur) if std::sync::Arc::ptr_eq(cur, token)) {
        *guard = None;
    }
}

/// 跑识别 `work`，直到完成或被取消；取消时返回本地化的「已取消」。
async fn detect_with_cancel<F>(lang: crate::i18n::Lang, work: F) -> Result<String, String>
where
    F: std::future::Future<Output = Result<String, String>>,
{
    let token = detect_cancel_register();
    let out = tokio::select! {
        result = work => result,
        _ = token.notified() => Err(crate::i18n::tr(lang, "cmd.detectCancelled").to_string()),
    };
    detect_cancel_clear(&token);
    out
}

/// 取消正在进行的「自动识别」等待（UI「取消」按钮调用）。无进行中识别则无操作。
#[tauri::command]
pub fn detect_cancel() {
    if let Some(token) = detect_cancel_slot().lock().unwrap().take() {
        token.notify_one();
    }
}

/// 生成 4 位识别码（瞬时配对用，无需强随机）。
fn gen_detect_code() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{:04}", nanos % 10000)
}

// ===== 版本自更新（self-update） =====

/// daemon 经 GUI Helper 推送的自更新态（弹窗进程内缓存，规避「事件早于前端监听」的竞态）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushedUpdateState {
    pub available: bool,
    pub latest_version: String,
    pub pending: bool,
    pub apply_mode: crate::update::UpdateApplyMode,
}

static PUSHED_UPDATE: std::sync::OnceLock<std::sync::Mutex<PushedUpdateState>> =
    std::sync::OnceLock::new();

fn pushed_update_slot() -> &'static std::sync::Mutex<PushedUpdateState> {
    PUSHED_UPDATE.get_or_init(|| std::sync::Mutex::new(PushedUpdateState::default()))
}

/// GUI Helper 读到 daemon 的 `UpdateState` 后写入此缓存（供弹窗挂载时拉取初值）。
pub fn set_pushed_update(state: PushedUpdateState) {
    if let Ok(mut slot) = pushed_update_slot().lock() {
        *slot = state;
    }
}

/// 弹窗挂载时拉取「已推送的自更新态」初值（之后变化经事件实时更新）。
#[tauri::command]
pub fn popup_update_state() -> PushedUpdateState {
    pushed_update_slot()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

/// 本地当前版本（编译期嵌入）。
#[tauri::command]
pub fn get_app_version() -> String {
    crate::update::current_version()
}

/// Check the latest stable release and immediately synchronize a successful result into the GUI
/// Host and daemon snapshot. Manual checks revalidate upstream caches and clear dismissed versions
/// in the same persisted-state transaction.
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    manual: bool,
) -> Result<crate::update::UpdateInfo, String> {
    let checked = if manual {
        crate::update::check_fresh().await
    } else {
        crate::update::check().await
    };
    let info = match checked {
        Ok(info) => crate::update::persist_check_result(info, manual),
        Err(error) => {
            if manual {
                crate::app::gui_host::sync_update_check_error(&app, &error.to_string());
            }
            return Err(error.to_string());
        }
    };
    crate::app::gui_host::sync_checked_update(&app, &info, manual);
    crate::client::notify_update_state_changed().await;
    Ok(info)
}

/// 取指定版本（tag `v<version>`）的更新日志（关于区「查看当前版本更新日志」用）。
#[tauri::command]
pub async fn update_get_version_notes(version: String) -> Result<String, String> {
    crate::update::notes::notes_for_tag(&version)
        .await
        .map_err(|e| e.to_string())
}

/// 取更新日志：`aggregate=true` 聚合「当前版本→最新版本」之间所有版本（懒加载）。
#[tauri::command]
pub async fn update_get_notes(aggregate: bool) -> Result<String, String> {
    if !aggregate {
        return crate::update::notes::latest_notes()
            .await
            .map_err(|e| e.to_string());
    }
    let current = crate::update::current_version();
    let to = {
        let st = crate::update::state::load();
        if st.latest_version.is_empty() {
            crate::update::check()
                .await
                .map_err(|e| e.to_string())?
                .latest_version
        } else {
            st.latest_version
        }
    };
    crate::update::notes::aggregated_notes(&current, &to)
        .await
        .map_err(|e| e.to_string())
}

/// 应用更新：把新二进制落盘（不 restart；换新交给 daemon drain）。下载进度经
/// `update_download_progress` 事件回传。
#[tauri::command]
pub async fn update_apply(app: AppHandle) -> Result<(), String> {
    crate::update::ensure_automatic_apply_allowed().map_err(|e| e.to_string())?;
    let updater = crate::update::select_updater();
    let app_for_cb = app.clone();
    let cb: crate::update::ProgressCb = Box::new(move |p| {
        let _ = app_for_cb.emit("update_download_progress", p);
    });
    updater.apply(Some(cb)).await.map_err(|e| e.to_string())?;
    crate::update::state::set_pending(true);
    crate::client::notify_update_applied().await;
    #[cfg(windows)]
    if app.try_state::<crate::app::popup_inbox::Inbox>().is_none() {
        app.exit(0);
    }
    Ok(())
}

/// Spawn the public `update prepare` helper. The helper waits for active requests before shutting
/// down the daemon and GUI Host; this command returns once that helper is safely detached.
#[tauri::command]
pub async fn update_prepare() -> Result<(), String> {
    blocking_command(move || {
        crate::update::spawn_manual_prepare().map_err(|error| error.to_string())
    })
    .await
}

/// Stop proactively prompting for one version (spec D9). Settings still lists it and a manual
/// check clears the record. The running daemon reloads the persisted state, so every open popup
/// and the tray drop the prompt at once; a stopped daemon is not started for it.
#[tauri::command]
pub async fn update_dismiss(version: String) {
    crate::update::state::dismiss(&version);
    crate::client::notify_update_state_changed().await;
}

/// 设置内更新后「重启设置页面」：用新二进制重开设置进程，再退出当前设置窗。
#[tauri::command]
pub async fn restart_settings(app: AppHandle) -> Result<(), String> {
    blocking_command(|| {
        use std::process::{Command, Stdio};
        let lang = crate::i18n::Lang::current();
        let exe = crate::executable::launch_path().map_err(|e| {
            crate::i18n::tr(lang, "cmd.locateExeFailed").replace("{e}", &e.to_string())
        })?;
        Command::new(exe)
            .arg("--settings")
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| crate::i18n::tr(lang, "cmd.openFailed").replace("{e}", &e.to_string()))?;
        Ok(())
    })
    .await?;
    app.exit(0);
    Ok(())
}

#[cfg(all(test, unix))]
mod agent_event_tests {
    use super::*;
    use crate::ipc::{self, transport, ClientMsg, HelloAck, HelloStatus, ServerMsg};
    use crate::onboarding::testutil;
    use serde_json::json;
    use tokio::io::BufReader;
    use tokio::runtime::Builder;

    async fn answer_hello(
        listener: &transport::Listener,
        agent_lifecycle_version: u32,
    ) -> BufReader<transport::Stream> {
        let mut peer = BufReader::new(listener.accept().await.unwrap().0);
        assert!(matches!(
            ipc::read_msg(&mut peer).await.unwrap(),
            Some(ClientMsg::Hello(_))
        ));
        ipc::write_msg(
            peer.get_mut(),
            &ServerMsg::HelloAck(HelloAck {
                protocol_version: ipc::PROTOCOL_VERSION,
                daemon_version: "test".into(),
                status: HelloStatus::Ok,
                agent_lifecycle_version,
                supports_collab_close: true,
                reason: None,
            }),
        )
        .await
        .unwrap();
        peer
    }

    async fn check_commands() {
        let path = testutil::throwaway_home().join("notes.txt");
        std::fs::write(&path, b"hello").unwrap();
        let path = path.to_string_lossy().into_owned();
        let listener = transport::bind().unwrap();
        let receipt = json!({
            "status": "accepted",
            "delivery": {"status": "hookQueued", "tier": "losslessHook", "pending": 1}
        });
        let commands = async {
            let result = interject_append(
                "s".into(),
                "read this".into(),
                Some(vec![path.clone()]),
                None,
                Some("append-1".into()),
            )
            .await
            .unwrap();
            assert_eq!(result, receipt);
            interject_clear("s".into()).await.unwrap();
            focus_request("r".into()).await.unwrap();
            agent_force_idle("s".into()).await.unwrap();
        };
        let daemon = async {
            for expected in [
                ClientMsg::InterjectAppend {
                    operation_id: Some("append-1".into()),
                    session_id: "s".into(),
                    text: "read this".into(),
                    attachments: vec![crate::models::FileAttachment {
                        path: path.clone(),
                        name: "notes.txt".into(),
                        size: 5,
                        is_image: false,
                    }],
                },
                ClientMsg::InterjectClear {
                    session_id: "s".into(),
                },
                ClientMsg::FocusRequest {
                    request_id: "r".into(),
                    settings_tab: None,
                },
                ClientMsg::AgentForceIdle {
                    session_id: "s".into(),
                },
            ] {
                // Readiness uses its own connection. Only sends need a delivery receipt.
                answer_hello(&listener, 1).await;
                let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                let event = ipc::read_msg::<_, ClientMsg>(&mut peer)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(json!(event), json!(expected));
                if matches!(event, ClientMsg::InterjectAppend { .. }) {
                    ipc::write_msg(
                        peer.get_mut(),
                        &ServerMsg::AgentMessage {
                            result: Ok(receipt.clone()),
                        },
                    )
                    .await
                    .unwrap();
                }
                assert!(ipc::read_msg::<_, ClientMsg>(&mut peer)
                    .await
                    .unwrap()
                    .is_none());
            }
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(commands, daemon);
        })
        .await
        .expect("commands must finish without an event reply");
    }

    #[test]
    fn commands_send_on_both_tokio_runtimes() {
        if !testutil::in_child() {
            return testutil::run_in_child(module_path!(), "commands_send_on_both_tokio_runtimes");
        }
        for mut builder in [Builder::new_current_thread(), Builder::new_multi_thread()] {
            let runtime = builder.enable_all().build().unwrap();
            runtime.block_on(runtime.spawn(check_commands())).unwrap();
        }
    }

    #[tokio::test]
    async fn sender_and_append_report_a_missing_daemon() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "sender_and_append_report_a_missing_daemon",
            );
        }
        testutil::throwaway_home();
        // Prevent automatic daemon startup so the direct connection also finds no listener.
        std::fs::create_dir(crate::daemon::lifecycle::spawn_lock_path()).unwrap();
        let error = crate::client::send_agent_event(ClientMsg::InterjectClear {
            session_id: "s".into(),
        })
        .await
        .unwrap_err();
        let append = interject_append("s".into(), "text".into(), None, None, None).await;
        assert_eq!(append, Err(error.to_string()));
    }

    #[tokio::test]
    async fn missing_attachment_fails_before_connecting() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "missing_attachment_fails_before_connecting",
            );
        }
        let missing = testutil::throwaway_home().join("missing.txt");
        let listener = transport::bind().unwrap();
        let files = Some(vec![missing.to_string_lossy().into_owned()]);
        tokio::select! {
            _ = listener.accept() => panic!("attachment validation must precede IPC"),
            result = interject_append("s".into(), "text".into(), files, None, None) => {
                assert!(result.unwrap_err().contains("missing.txt"));
            }
        }
    }

    #[tokio::test]
    async fn sync_hook_sends_observations_only_to_capable_peers() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "sync_hook_sends_observations_only_to_capable_peers",
            );
        }
        testutil::throwaway_home();
        let listener = transport::bind().unwrap();
        let msg: ClientMsg = serde_json::from_value(json!({
            "type": "agentEvent", "agent": "claude", "event": "turn-end", "session_id": "s",
            "observation": { "result": { "outcome": "interrupted" } }
        }))
        .unwrap();
        for version in [1, 0] {
            let event = msg.clone();
            let hook = std::thread::spawn(move || crate::client::report_agent_event(event));
            answer_hello(&listener, 1).await;
            let mut peer = answer_hello(&listener, version).await;
            let received = ipc::read_msg::<_, ClientMsg>(&mut peer).await.unwrap();
            hook.join().unwrap();
            assert_eq!(json!(received), json!((version == 1).then_some(&msg)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_icon_data_url_keeps_the_async_ipc_contract() {
        fn check<F: std::future::Future<Output = Result<String, String>> + Send>(
            _: fn(tauri::Window, AppHandle, String, Option<String>) -> F,
        ) {
        }
        check(file_icon_data_url);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn get_settings_fast_redacts_fallbacks_and_early_saves_preserve_them() {
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "get_settings_fast_redacts_fallbacks_and_early_saves_preserve_them",
            );
        }
        testutil::throwaway_home();
        assert!(crate::secrets::writes_disabled());
        let path = crate::paths::config_file();
        let mut raw = json!({"channels": {
            "dingding": {"clientSecret":"fixture-ding"},
            "feishu": {"appSecret":"fixture-feishu"},
            "telegram": {"botToken":"fixture-telegram"},
            "slack": {"botToken":"fixture-slack-bot", "appToken":"fixture-slack-app"},
            "ios": {"password":"fixture-ios"}
        }});
        crate::config_store::write_raw_to(&path, &raw).unwrap();
        let disk = AppConfig::load_without_secrets();

        let mut fast = get_settings_fast().await.unwrap();
        let json = serde_json::to_value(&fast).unwrap();
        assert_eq!(json["secretsReady"], false);
        assert!(json.get("secretsPresent").is_none());
        assert!(!json.to_string().contains("fixture-"));
        assert!(redact_settings_secrets(&mut fast.config) == SecretsPresent::default());
        let full = get_settings().await.unwrap();
        assert_eq!(
            fast.everyday_integrations_read_only,
            full.everyday_integrations_read_only
        );
        assert_eq!(
            serde_json::to_value(&fast.config).unwrap(),
            serde_json::to_value(&full.config).unwrap()
        );

        save_settings_sync(
            vec![set_setting("general.theme", json!("dark"))],
            SecretActions::default(),
        )
        .unwrap();
        let saved = AppConfig::load_without_secrets();
        assert_eq!(saved.general.theme, ThemeMode::Dark);
        assert_eq!(
            serde_json::to_value(saved.channels).unwrap(),
            serde_json::to_value(disk.channels).unwrap()
        );
        let flags = get_settings_secret_presence().await.unwrap();
        assert!(flags == full.secrets_present);
        raw["general"] = json!({"theme":"dark"});
        assert_eq!(crate::config_store::read_raw_strict_at(&path).unwrap(), raw);
        let flags = serde_json::to_value(flags).unwrap();
        assert_eq!(flags.as_object().unwrap().len(), 6);
        assert!(flags
            .as_object()
            .unwrap()
            .values()
            .all(|value| value == true));

        save_settings_sync(
            vec![],
            SecretActions {
                telegram_token: SecretAction::Clear { strict: false },
                slack_bot_token: SecretAction::Set {
                    value: "replacement".into(),
                },
                ..Default::default()
            },
        )
        .unwrap();
        let channels = AppConfig::load_without_secrets().channels;
        assert!(channels.telegram.bot_token.is_empty());
        assert_eq!(channels.slack.bot_token, "replacement");
        assert_eq!(channels.slack.app_token, "fixture-slack-app");
    }

    #[test]
    fn get_settings_fast_never_resolves_keychain_secrets() {
        let source = include_str!("commands.rs");
        let body = source
            .split_once("pub async fn get_settings_fast(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert!(body.contains("AppConfig::load_without_secrets()"));
        assert!(!body.contains("AppConfig::load()"));
        assert!(!body.contains("secrets::"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refreshed_settings_keeps_hidden_workspaces_out_of_the_task_picker() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "refreshed_settings_keeps_hidden_workspaces_out_of_the_task_picker",
            );
        }
        let dir = testutil::throwaway_home().join("project");
        std::fs::create_dir(&dir).unwrap();
        let workspace = agent_task_workspace_add(dir.to_string_lossy().into_owned())
            .await
            .unwrap();
        let path = workspace.path;
        agent_task_workspace_pin(path.clone(), true).await.unwrap();
        agent_task_workspace_hide(path.clone(), true).await.unwrap();
        let settings = agent_task_workspaces(Some(true)).await;
        assert!(settings
            .iter()
            .any(|item| item.path == path && item.pinned && item.hidden));
        assert!(new_task_projects()
            .await
            .iter()
            .all(|item| item.path != path));
        assert!(new_task_projects_refreshed()
            .await
            .iter()
            .all(|item| item.path != path));
        agent_task_workspace_forget(path.clone()).await.unwrap();
        assert_eq!(
            agent_task_workspace_pin(path, true).await.unwrap_err(),
            "workspace not found"
        );
    }

    fn set_setting(path: &str, value: serde_json::Value) -> crate::config_store::ConfigPatchOp {
        crate::config_store::ConfigPatchOp::Set {
            path: path.into(),
            value,
        }
    }

    #[test]
    fn settings_secret_actions_keep_clear_compatible_and_forward_strict_imports() {
        use crate::config_store::SecretOp;
        use crate::secrets;
        let actions: SecretActions = serde_json::from_value(serde_json::json!({
            "telegramToken": {"kind":"clear"},
            "slackBotToken": {"kind":"set","value":"replacement"},
            "iosBrokerPassword": {"kind":"clear","strict":true}
        }))
        .unwrap();
        let edits: HashMap<_, _> = actions
            .into_edits()
            .into_iter()
            .map(|edit| (edit.account, edit.op))
            .collect();
        assert_eq!(edits[secrets::ACCOUNT_DINGTALK_SECRET], SecretOp::Unchanged);
        assert_eq!(edits[secrets::ACCOUNT_FEISHU_SECRET], SecretOp::Unchanged);
        assert_eq!(edits[secrets::ACCOUNT_SLACK_APP_TOKEN], SecretOp::Unchanged);
        assert_eq!(
            edits[secrets::ACCOUNT_TELEGRAM_TOKEN],
            SecretOp::Clear { strict: false }
        );
        assert_eq!(
            edits[secrets::ACCOUNT_SLACK_BOT_TOKEN],
            SecretOp::Set("replacement".into())
        );
        assert_eq!(
            edits[secrets::ACCOUNT_IOS_BROKER_PASSWORD],
            SecretOp::Clear { strict: true }
        );
    }

    #[test]
    fn settings_secret_presence_leaves_plaintext_migration_locking_to_load() {
        // The isolated target withholds the keychain. The config tests exercise successful
        // migration with a fake store, which can only acquire the lock if this caller does not.
        let body = include_str!("commands.rs")
            .split_once("pub async fn get_settings_secret_presence(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert!(body.contains("AppConfig::load()"));
        assert!(!body.contains("FileLock"));
    }

    #[test]
    fn settings_preflight_rejects_dedicated_secret_and_non_leaf_edits() {
        use crate::config_store::ConfigPatchOp::Remove;
        use serde_json::json;

        for path in [
            "general.collaborationStyle",
            "general.collaborationStyleCustomText",
            "general.agentCollaborationStyles.pi",
            "agentCollaboration.enabled",
            "sessionTitle.perAgent.codex",
        ] {
            assert_eq!(
                prepare_settings_save(vec![Remove { path: path.into() }]).unwrap_err(),
                "dedicated settings must use their own save command"
            );
        }
        for spec in crate::config::SECRET_SPECS {
            assert_eq!(
                prepare_settings_save(vec![set_setting(spec.account, json!("direct"))])
                    .unwrap_err(),
                "secrets must be updated via secretActions"
            );
        }
        for path in [
            "general",
            "channels",
            "channels.ios",
            "agentTasks.launchCommands",
            "future.key",
        ] {
            assert!(prepare_settings_save(vec![Remove { path: path.into() }]).is_err());
        }
        assert!(prepare_settings_save(vec![set_setting("channels.ios", json!({}))]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn save_settings_keeps_sparse_defaults_unpinned_and_preserves_cli_edits() {
        use crate::config_store::{self, ConfigPatchOp};
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "save_settings_keeps_sparse_defaults_unpinned_and_preserves_cli_edits",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let raw = || config_store::read_raw_strict_at(&path).unwrap();
        let saved = save_settings_sync(vec![], SecretActions::default()).unwrap();
        assert_eq!(
            saved.history_limit,
            Some(crate::config::DEFAULT_HISTORY_LIMIT)
        );
        assert!(!path.exists() && !path.with_extension("lock").exists());

        let (ops, needs_daemon) =
            prepare_settings_save(vec![set_setting("general.theme", json!("dark"))]).unwrap();
        assert!(!needs_daemon);
        save_settings_sync(ops, SecretActions::default()).unwrap();
        assert_eq!(raw(), json!({"general":{"theme":"dark"}}));

        let (ops, _) = prepare_settings_save(vec![
            set_setting("general.quickReplies", json!(["  one  ", " ", "two"])),
            set_setting("channels.popup.windowMode", json!("merged")),
        ])
        .unwrap();
        // A different writer commits between Settings preflight and the locked save.
        let latest = json!({
            "general":{"theme":"dark","newWindowDesign":false,"historyLimit":500,"future":1},
            "channels":{"autoActivation":false},
            "future":{"enabled":true}
        });
        config_store::write_raw_to(&path, &latest).unwrap();
        let saved = save_settings_sync(ops, SecretActions::default()).unwrap();
        assert!(!saved.new_window_design);
        assert_eq!(saved.history_limit, Some(500));
        let mut expected = latest.clone();
        expected["general"]["quickReplies"] = json!(["one", "two"]);
        expected["channels"]["popup"] = json!({"windowMode":"merged"});
        assert_eq!(raw(), expected);

        let (ops, _) = prepare_settings_save(vec![
            set_setting("general.quickReplies", json!(null)),
            ConfigPatchOp::Remove {
                path: "channels.popup.windowMode".into(),
            },
        ])
        .unwrap();
        save_settings_sync(ops, SecretActions::default()).unwrap();
        assert_eq!(raw(), latest);
    }

    #[cfg(unix)]
    #[test]
    fn settings_repair_legacy_task_lifecycle() {
        use crate::config_store::ConfigPatchOp::Remove;
        use crate::onboarding::testutil;
        use serde_json::json;

        if !testutil::in_child() {
            return testutil::run_in_child(module_path!(), "settings_repair_legacy_task_lifecycle");
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let raw = || crate::config_store::read_raw_strict_at(&path).unwrap();
        let lifecycle = "general.daemonLifecycle";
        let error = "agentTasks.enabled requires general.daemonLifecycle = keepalive";
        let remove = |key: &str| Remove { path: key.into() };
        let save = |op| {
            let (ops, needs_daemon) = prepare_settings_save(vec![op]).unwrap();
            assert!(!needs_daemon);
            save_settings_sync(ops, SecretActions::default()).unwrap();
        };
        for mode in [None, Some("activity"), Some("keepalive")] {
            let mut seed = json!({"agentTasks":{"enabled":true}});
            if let Some(mode) = mode {
                seed["general"] = json!({"daemonLifecycle":mode});
            }
            let reset = || crate::config_store::write_raw_to(&path, &seed).unwrap();
            reset();
            let activity = set_setting(lifecycle, json!("activity"));
            for ops in [
                vec![activity.clone()],
                vec![remove(lifecycle)],
                vec![activity, set_setting("agentTasks.enabled", json!(true))],
            ] {
                assert_eq!(prepare_settings_save(ops.clone()).unwrap_err(), error);
                assert_eq!(
                    save_settings_sync(ops, SecretActions::default()).unwrap_err(),
                    error
                );
            }
            assert!(prepare_settings_save(vec![remove("general")]).is_err());
            assert!(save_settings_sync(vec![remove("general")], SecretActions::default()).is_err());
            assert_eq!(raw(), seed);
            if mode == Some("keepalive") {
                continue;
            }
            save(set_setting("general.language", json!("zh")));
            assert_eq!(
                raw()["general"],
                json!({"language":"zh","daemonLifecycle":"keepalive"})
            );
            let mut themed = seed.clone();
            themed["general"]["theme"] = json!("dark");
            crate::config_store::write_raw_to(&path, &themed).unwrap();
            save(remove("general.theme"));
            assert_eq!(raw()["general"], json!({"daemonLifecycle":"keepalive"}));
            reset();
            save(set_setting("agentTasks.enabled", json!(false)));
            assert_eq!(raw()["agentTasks"]["enabled"], false);
            assert_eq!(raw()["general"], seed["general"]);
            reset();
            save(remove("agentTasks.enabled"));
            assert_eq!(raw()["general"], seed["general"]);
        }
        let (pending, _) = prepare_settings_save(vec![remove("general.theme")]).unwrap();
        crate::config_store::write_raw_to(&path, &json!({"agentTasks":{"enabled":true}})).unwrap();
        let (repair, _) = prepare_settings_save(vec![remove("general.theme")]).unwrap();
        save_settings_sync(pending, SecretActions::default()).unwrap();
        assert_eq!(raw()["general"]["daemonLifecycle"], "keepalive");
        crate::config_store::write_raw_to(&path, &json!({})).unwrap();
        save_settings_sync(repair, SecretActions::default()).unwrap();
        assert_eq!(raw(), json!({}));
    }

    #[cfg(unix)]
    #[test]
    fn settings_validate_before_secret_edits_and_enforce_agent_task_keepalive() {
        use crate::config_store;
        use crate::onboarding::testutil;
        use serde_json::json;
        use std::os::unix::fs::MetadataExt;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "settings_validate_before_secret_edits_and_enforce_agent_task_keepalive",
            );
        }
        testutil::throwaway_home();
        assert!(crate::secrets::writes_disabled());
        let path = crate::paths::config_file();
        let raw = || config_store::read_raw_strict_at(&path).unwrap();
        let original = json!({"channels":{"ios":{"password":"fixture-ios"}}});
        config_store::write_raw_to(&path, &original).unwrap();
        let clear = || SecretActions {
            ios_broker_password: SecretAction::Clear { strict: true },
            ..Default::default()
        };

        let inode = std::fs::metadata(&path).unwrap().ino();
        let invalid = vec![set_setting("channels.ios.port", json!("invalid"))];
        assert!(prepare_settings_save(invalid.clone()).is_err());
        assert!(!path.with_extension("lock").exists());
        assert!(save_settings_sync(invalid, clear()).is_err());
        assert_eq!(raw(), original);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);

        // Another save enables tasks after an activity-mode change has passed preflight.
        let activity = vec![set_setting("general.daemonLifecycle", json!("activity"))];
        let (pending, _) = prepare_settings_save(activity.clone()).unwrap();
        let (ops, needs_daemon) =
            prepare_settings_save(vec![set_setting("agentTasks.enabled", json!(true))]).unwrap();
        assert!(needs_daemon);
        assert_eq!(raw(), original);
        save_settings_sync(ops, SecretActions::default()).unwrap();
        let mut enabled = original;
        enabled["agentTasks"] = json!({"enabled":true});
        enabled["general"] = json!({"daemonLifecycle":"keepalive"});
        assert_eq!(raw(), enabled);

        let inode = std::fs::metadata(&path).unwrap().ino();
        let error = "agentTasks.enabled requires general.daemonLifecycle = keepalive";
        assert_eq!(prepare_settings_save(activity).unwrap_err(), error);
        assert_eq!(save_settings_sync(pending, clear()).unwrap_err(), error);
        assert_eq!(raw(), enabled);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);

        save_settings_sync(vec![], clear()).unwrap();
        enabled.as_object_mut().unwrap().remove("channels");
        assert_eq!(raw(), enabled);
    }

    #[test]
    fn todo_project_ranking_keeps_finished_workspace_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("todos.json");
        let lock = dir.path().join("todos.lock");
        let ids = ["one", "two", "three"].map(|text| {
            crate::todos::add_at(&path, &lock, "/w/app", text)
                .unwrap()
                .id
        });
        crate::todos::add_at(&path, &lock, "/w/blog", "pending").unwrap();
        let workspaces =
            [("/w/app", 3), ("/w/blog", 2), ("/w/unused", 1)].map(|(path, last_used_at)| {
                crate::agents::workspaces::Workspace {
                    path: path.into(),
                    label: path.into(),
                    last_used_at,
                    agents: Vec::new(),
                    pinned: false,
                    hidden: false,
                }
            });
        let rank = || {
            let file = crate::todos::read_checked_at(&path).unwrap();
            rank_todo_projects(&file, workspaces.to_vec(), None, [], crate::todos::now_ms())
        };
        let before = rank();
        assert_eq!(before[0].count, 3);
        crate::todos::take_at(&path, &lock, "/w/app", &ids, 10);
        let after = rank();
        let sections = |rows: &[RankedTodoProject]| {
            rows.iter()
                .map(|row| (row.key.clone(), row.section))
                .collect::<Vec<_>>()
        };
        assert_eq!(sections(&before), sections(&after));
        assert_eq!(
            sections(&after),
            [
                ("/w/app".to_string(), "withTodos"),
                ("/w/blog".to_string(), "withTodos"),
                ("/w/unused".to_string(), "recent"),
            ]
        );
        assert_eq!((after[0].count, after[0].history), (0, 3));
    }

    #[test]
    fn todo_project_ranking_requires_a_registry_link_for_history_only_orphans() {
        let linked = String::from("/w/linked");
        let cloud = String::from("icloud:github.com/acme/app");
        let unused = String::from("/w/unused");
        let file = serde_json::from_value(serde_json::json!({
            "history": {
                "/w/orphan": [{ "id": "o", "text": "finished" }],
                (linked.as_str()): [{ "id": "l", "text": "finished" }],
                (cloud.as_str()): [{ "id": "c", "text": "finished" }]
            }
        }))
        .unwrap();
        let rows = rank_todo_projects(
            &file,
            Vec::new(),
            None,
            [&linked, &cloud, &unused],
            crate::todos::now_ms(),
        );
        assert_eq!(
            rows.iter()
                .map(|row| (row.key.as_str(), row.section, row.count, row.history))
                .collect::<Vec<_>>(),
            [
                (cloud.as_str(), "withTodos", 0, 1),
                (linked.as_str(), "withTodos", 0, 1),
            ]
        );
    }

    /// The projects with todos rank by use, not by what happens around them right now.
    mod usage_ranking {
        use super::*;

        const DAY: u64 = 24 * 60 * 60 * 1000;
        const NOW: u64 = 1_800_000_000_000;

        /// A todo file from `(project, [(todo id, created_at_ms)])` lists of pending and of
        /// finished todos.
        fn todo_file(
            pending: &[(&str, &[(&str, u64)])],
            finished: &[(&str, &[(&str, u64)])],
        ) -> crate::todos::TodoFile {
            let rows = |lists: &[(&str, &[(&str, u64)])]| {
                lists
                    .iter()
                    .map(|(project, todos)| {
                        let todos: Vec<_> = todos
                            .iter()
                            .map(|(id, created)| {
                                serde_json::json!({ "id": id, "text": id, "createdAtMs": created })
                            })
                            .collect();
                        (project.to_string(), todos)
                    })
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            serde_json::from_value(serde_json::json!({
                "projects": rows(pending),
                "history": rows(finished),
            }))
            .unwrap()
        }

        fn workspace_used(
            path: &str,
            last_used_at: u64,
            pinned: bool,
        ) -> crate::agents::workspaces::Workspace {
            crate::agents::workspaces::Workspace {
                last_used_at,
                ..workspace(path, pinned, false)
            }
        }

        fn ranked(
            file: &crate::todos::TodoFile,
            workspaces: Vec<crate::agents::workspaces::Workspace>,
            agents: Option<&serde_json::Value>,
        ) -> Vec<(String, &'static str)> {
            rank_todo_projects(file, workspaces, agents, [], NOW)
                .into_iter()
                .map(|row| (row.key, row.section))
                .collect()
        }

        fn keys<'a>(rows: &'a [(String, &'static str)]) -> Vec<&'a str> {
            rows.iter().map(|(key, _)| key.as_str()).collect()
        }

        #[test]
        fn the_most_written_project_comes_first_whatever_an_agent_or_a_pin_says() {
            let old = NOW - 90 * DAY;
            let file = todo_file(
                &[
                    (
                        "/w/hot",
                        &[
                            ("h1", NOW - DAY),
                            ("h2", NOW - 2 * DAY),
                            ("h3", NOW - 3 * DAY),
                        ],
                    ),
                    ("/w/steady", &[("s1", NOW - 10 * DAY)]),
                    // Nothing written lately, but five todos wait.
                    (
                        "/w/dormant",
                        &[
                            ("d1", old),
                            ("d2", old),
                            ("d3", old),
                            ("d4", old),
                            ("d5", old),
                        ],
                    ),
                    // A pinned workspace that an Agent works in right now, with one old todo.
                    ("/w/launcher", &[("l1", old)]),
                ],
                &[("/w/steady", &[("s2", NOW - 20 * DAY)])],
            );
            let workspaces = || {
                vec![
                    workspace_used("/w/hot", 1, false),
                    workspace_used("/w/steady", 2, false),
                    workspace_used("/w/dormant", 3, false),
                    workspace_used("/w/launcher", 99, true),
                ]
            };
            let agents = serde_json::json!([{ "state": "working", "cwd": "/w/launcher" }]);

            let with_agents = ranked(&file, workspaces(), Some(&agents));
            assert_eq!(
                keys(&with_agents),
                ["/w/hot", "/w/steady", "/w/dormant", "/w/launcher"]
            );
            // The window paints before the daemon's Agent snapshot arrives and again after it: the
            // list must not move between the two.
            assert_eq!(with_agents, ranked(&file, workspaces(), None));
        }

        #[test]
        fn only_todos_written_within_thirty_days_count_and_a_restored_one_counts_once() {
            let since = NOW - 30 * DAY;
            let file = todo_file(
                &[
                    // On the edge of the window counts, a millisecond before it does not.
                    ("/w/at-edge", &[("e1", since)]),
                    ("/w/just-outside", &[("o1", since - 1), ("o2", since - 1)]),
                    // Finished, restored and finished again: three records, one todo.
                    ("/w/restored", &[("r1", NOW - DAY)]),
                ],
                &[
                    ("/w/restored", &[("r1", NOW - DAY), ("r1", NOW - DAY)]),
                    ("/w/finished", &[("f1", NOW - DAY), ("f2", NOW - 2 * DAY)]),
                ],
            );
            // A project with finished todos only is listed through its workspace.
            let rows = ranked(&file, vec![workspace_used("/w/finished", 1, false)], None);
            assert_eq!(
                keys(&rows),
                // Two written; one written and three held; one written and one held; none
                // written lately.
                [
                    "/w/finished",
                    "/w/restored",
                    "/w/at-edge",
                    "/w/just-outside"
                ]
            );
        }

        #[test]
        fn projects_tied_on_use_fall_back_to_the_directory_this_mac_used_then_the_name() {
            let day = NOW - DAY;
            let file = todo_file(
                &[
                    ("/w/zeta", &[("z", day)]),
                    ("/w/alpha", &[("a", day)]),
                    ("/w/beta", &[("b", day)]),
                    // Two directories of one repository hold the same todo, so they always tie:
                    // the one used last stands for the repository.
                    ("/w/app", &[("p", day)]),
                    ("/w/app-wt", &[("p", day)]),
                ],
                &[],
            );
            let workspaces = vec![
                workspace_used("/w/zeta", 5, false),
                workspace_used("/w/app", 1, false),
                workspace_used("/w/app-wt", 9, false),
            ];
            let rows = ranked(&file, workspaces, None);
            assert_eq!(
                keys(&rows),
                ["/w/app-wt", "/w/zeta", "/w/app", "/w/alpha", "/w/beta"]
            );
        }

        #[test]
        fn a_project_that_exists_only_in_icloud_ranks_by_its_todos_like_any_other() {
            let cloud = String::from("icloud:github.com/acme/leap");
            let file = todo_file(
                &[
                    (cloud.as_str(), &[("c1", NOW - DAY), ("c2", NOW - 2 * DAY)]),
                    ("/w/local", &[("l1", NOW - 60 * DAY)]),
                ],
                &[],
            );
            // The local project has a pinned workspace and an Agent at work; the cloud one has
            // no directory on this Mac, so no workspace and no Agent can ever be there.
            let agents = serde_json::json!([{ "state": "working", "cwd": "/w/local" }]);
            let rows = rank_todo_projects(
                &file,
                vec![workspace_used("/w/local", 99, true)],
                Some(&agents),
                [&cloud],
                NOW,
            );
            assert_eq!(
                rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
                [cloud.as_str(), "/w/local"]
            );
            // The Agent still shows on the row of its project.
            assert_eq!(rows[1].activity_rank, 0);
        }

        #[test]
        fn projects_without_todos_still_rank_by_agent_pin_and_use_of_the_workspace() {
            let file = todo_file(&[], &[]);
            let workspaces = vec![
                workspace_used("/w/recent", 9, false),
                workspace_used("/w/pinned", 1, true),
            ];
            let agents = serde_json::json!([
                { "state": "idle", "cwd": "/w/idle" },
                { "state": "working", "cwd": "/w/working" },
            ]);
            let rows = ranked(&file, workspaces, Some(&agents));
            assert_eq!(
                keys(&rows),
                ["/w/working", "/w/idle", "/w/pinned", "/w/recent"]
            );
            assert!(rows.iter().all(|(_, section)| *section == "recent"));
        }
    }

    #[test]
    fn todo_entry_view_carries_the_thread_and_what_it_waits_for() {
        use crate::todos::{Actor, AskedOption};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("todos.json");
        let lock = dir.path().join("todos.lock");
        let id = crate::todos::add_at(&path, &lock, "/w/app", "ship it")
            .unwrap()
            .id;
        let agent = Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("conversation-secret".into()),
        };
        crate::todos::write_note_at(
            &path,
            &lock,
            "/w/app",
            &id,
            &agent,
            "reading the sidebar",
            &[],
            dir.path(),
            1_000,
        )
        .unwrap();
        crate::todos::ask_at(
            &path,
            &lock,
            "/w/app",
            &id,
            &agent,
            "Rename it?",
            &[AskedOption::new("Yes", true), AskedOption::new("No", false)],
            2_000,
        )
        .unwrap();

        let entry = crate::todos::list_at(&path, "/w/app").pop().unwrap();
        let view = serde_json::to_value(TodoEntryView::from(entry)).unwrap();
        assert_eq!(view["thread"][0]["kind"], "note");
        assert_eq!(view["thread"][0]["text"], "reading the sidebar");
        assert_eq!(
            view["thread"][0]["by"],
            serde_json::json!({ "kind": "agent", "agentKind": "cursor" })
        );
        assert_eq!(view["thread"][1]["kind"], "question");
        assert_eq!(
            view["thread"][1]["options"][0],
            serde_json::json!({ "text": "Yes", "recommended": true })
        );
        assert!(view["thread"][1]["answer"].is_null());
        assert_eq!(view["waiting"]["question"], "Rename it?");
        assert_eq!(view["waiting"]["open"], 1);
        assert_eq!(view["waiting"]["askedAtMs"], 2_000);
        // The conversation an Agent writes from stays on this Mac, window included.
        assert!(!view.to_string().contains("conversation-secret"));
    }

    #[test]
    fn todo_entry_view_stops_waiting_once_the_question_is_answered() {
        use crate::todos::{Actor, AskedOption, Reply};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("todos.json");
        let lock = dir.path().join("todos.lock");
        let id = crate::todos::add_at(&path, &lock, "/w/app", "ship it")
            .unwrap()
            .id;
        let agent = Actor::Agent {
            agent_kind: "claude".into(),
            session_id: None,
        };
        let asked = crate::todos::ask_at(
            &path,
            &lock,
            "/w/app",
            &id,
            &agent,
            "Which one?",
            &[AskedOption::new("A", false), AskedOption::new("B", false)],
            1_000,
        )
        .unwrap();
        crate::todos::answer_at(
            &path,
            &lock,
            "/w/app",
            &id,
            &asked.item.id,
            &Actor::Human,
            &Reply {
                selected: vec!["B".into()],
                text: Some("the second".into()),
            },
            2_000,
        )
        .unwrap();

        let entry = crate::todos::list_at(&path, "/w/app").pop().unwrap();
        let view = serde_json::to_value(TodoEntryView::from(entry)).unwrap();
        assert!(view["waiting"].is_null());
        assert_eq!(
            view["thread"][0]["answer"],
            serde_json::json!({
                "atMs": 2_000,
                "by": { "kind": "human" },
                "selected": ["B"],
                "text": "the second"
            })
        );
    }

    #[test]
    fn todo_entry_view_leaves_out_thread_items_it_does_not_know() {
        let entry: crate::todos::TodoEntry = serde_json::from_value(serde_json::json!({
            "id": "t",
            "text": "x",
            "createdAtMs": 1,
            "thread": [
                { "id": "a", "atMs": 1, "by": { "kind": "human" },
                  "body": { "kind": "note", "text": "hi" } },
                { "id": "b", "atMs": 2, "by": { "kind": "human" },
                  "body": { "kind": "poll", "votes": 3 } }
            ]
        }))
        .unwrap();
        let view = serde_json::to_value(TodoEntryView::from(entry)).unwrap();
        let thread = view["thread"].as_array().unwrap();
        assert_eq!(thread.len(), 1);
        assert_eq!(thread[0]["id"], "a");
        assert!(view["waiting"].is_null());
    }

    #[cfg(unix)]
    #[test]
    fn agent_collaboration_settings_sanitize_and_persist() {
        use crate::config::{AgentCollaborationConfig, CollabPolicy};
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "agent_collaboration_settings_sanitize_and_persist",
            );
        }
        testutil::throwaway_home();
        let mut initial = AppConfig::default();
        assert_eq!(initial.agent_collaboration.max_children_per_parent, 24);
        assert_eq!(initial.agent_collaboration.auto_close_grace_secs, 600);
        initial.channels.telegram.bot_token = "test-fallback".into();
        initial.save_to(&crate::paths::config_file()).unwrap();
        let saved = save_agent_collaboration_settings_sync(
            AgentCollaborationConfig {
                max_depth: 0,
                max_children_per_parent: 100,
                auto_close_grace_secs: 86_401,
                targets: [("unknown".into(), CollabPolicy::Allow)].into(),
                pairs: [
                    ("claude->codex".into(), CollabPolicy::Deny),
                    ("invalid".into(), CollabPolicy::Allow),
                ]
                .into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(saved.max_depth, 1);
        assert_eq!(saved.max_children_per_parent, 64);
        assert_eq!(saved.auto_close_grace_secs, 86_400);
        assert!(saved.targets.is_empty());
        assert_eq!(saved.pairs.len(), 1);
        assert_eq!(saved.pairs["claude->codex"], CollabPolicy::Deny);
        let disk = AppConfig::try_load_without_secrets().unwrap();
        assert_eq!(disk.agent_collaboration.enabled, None);
        assert_eq!(disk.agent_collaboration.for_display(), saved);
        assert_eq!(disk.channels.telegram.bot_token, "test-fallback");
    }

    #[cfg(unix)]
    #[test]
    fn agent_collaboration_stale_settings_preserve_remembered_rules_and_explicit_removals() {
        use crate::config::{AgentCollaborationConfig, CollabPolicy::*};
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "agent_collaboration_stale_settings_preserve_remembered_rules_and_explicit_removals",
            );
        }
        let previous = save_agent_collaboration_settings_sync(
            AgentCollaborationConfig {
                enabled: Some(true),
                pairs: [("claude->pi".into(), Deny), ("pi->codex".into(), Ask)].into(),
                targets: [("pi".into(), Ask)].into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        AppConfig::update_agent_collaboration(|rules| {
            rules.pairs.insert("codex->pi".into(), Allow);
            rules.pairs.remove("pi->codex");
            rules.targets.insert("pi".into(), Allow);
        })
        .unwrap();
        let mut edited = previous.clone();
        edited.enabled = Some(false);
        edited.pairs.remove("claude->pi");
        let saved = save_agent_collaboration_settings_sync(edited, Some(previous)).unwrap();
        assert_eq!(saved.enabled, Some(false));
        assert_eq!(saved.pairs, [("codex->pi".into(), Allow)].into());
        assert_eq!(saved.targets["pi"], Allow);
        assert_eq!(
            AppConfig::load_without_secrets()
                .agent_collaboration
                .for_display(),
            saved
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_title_settings_save_and_refresh_only_the_instructions_they_change() {
        use crate::config::SessionTitleConfig;
        use crate::integrations::agent_rules::{self, AgentTarget, Variant};
        use crate::onboarding::testutil;
        use serde_json::json;
        use std::os::unix::fs::MetadataExt;
        const RULE: &str = "name the conversation by ";
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "session_title_settings_save_and_refresh_only_the_instructions_they_change",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let raw = || crate::config_store::read_raw_strict_at(&path).unwrap();
        agent_rules::install_variant_unlocked(AgentTarget::Cursor, Variant::Cli).unwrap();
        crate::integrations::grok_skill::install().unwrap();
        let cursor_file = crate::paths::cursor_rule_file();
        let grok_file = crate::paths::grok_skill_md();
        let has_rule =
            |path: &std::path::Path| std::fs::read_to_string(path).unwrap().contains(RULE);
        assert!(has_rule(&cursor_file) && has_rule(&grok_file));
        let applied = |saved: &SessionTitleSaved| {
            let mut agents: Vec<_> = saved
                .results
                .iter()
                .filter(|result| result.applied)
                .map(|result| result.agent.clone())
                .collect();
            agents.sort();
            agents
        };

        // Other switches must not turn the displayed default into a permanent preference.
        let initial = SessionTitleConfig::default().for_display();
        let mut settings = initial.clone();
        settings.record_history = false;
        let saved =
            save_session_title_settings_sync(settings, Some(initial.clone()), None).unwrap();
        assert!(saved.results.is_empty());
        assert_eq!(saved.session_title.enabled, Some(true));
        assert_eq!(raw(), json!({"sessionTitle":{"recordHistory":false}}));

        // A second form changes only the master switch from its earlier baseline.
        let off = SessionTitleConfig {
            enabled: Some(false),
            ..SessionTitleConfig::default()
        };
        let saved = save_session_title_settings_sync(off, Some(initial), None).unwrap();
        assert_eq!(saved.session_title.enabled, Some(false));
        assert!(!saved.session_title.record_history);
        assert_eq!(applied(&saved), ["cursor", "grok"]);
        assert!(!has_rule(&cursor_file) && !has_rule(&grok_file));
        assert_eq!(
            AppConfig::load_without_secrets().session_title.enabled,
            Some(false)
        );
        assert!(!crate::prompts::cli_reference().contains(RULE));

        // Turning it back on restores the rule for every integrated Agent and persists Some(true).
        let on = SessionTitleConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let saved = save_session_title_settings_sync(on, None, None).unwrap();
        assert_eq!(applied(&saved), ["cursor", "grok"]);
        assert!(has_rule(&cursor_file) && has_rule(&grok_file));
        assert_eq!(
            AppConfig::load_without_secrets().session_title.enabled,
            Some(true)
        );

        // Back on with one Agent's row off: only that Agent's rule is removed.
        let mut one_off = SessionTitleConfig {
            enabled: Some(true),
            ..Default::default()
        };
        one_off.per_agent.cursor = false;
        let saved = save_session_title_settings_sync(one_off, None, None).unwrap();
        assert_eq!(raw()["sessionTitle"]["perAgent"], json!({"cursor":false}));
        assert_eq!(applied(&saved), ["cursor"]);
        assert!(!has_rule(&cursor_file));
        assert!(has_rule(&grok_file));

        // The other sync and history switches change no instructions.
        let mut quiet = AppConfig::load_without_secrets().session_title;
        quiet.sync_terminal = false;
        quiet.record_history = false;
        let saved = save_session_title_settings_sync(quiet, None, None).unwrap();
        assert!(saved.results.is_empty());
        let stored = AppConfig::load_without_secrets().session_title;
        assert!(!stored.sync_terminal && !stored.record_history && stored.sync_native);

        // Retry refreshes all integrations without replacing a newer edit or the file itself.
        let mut latest = raw();
        latest["sessionTitle"]["syncNative"] = json!(false);
        crate::config_store::write_raw_to(&path, &latest).unwrap();
        let inode = std::fs::metadata(&path).unwrap().ino();
        let retried =
            save_session_title_settings_sync(stored.clone(), Some(stored), Some(true)).unwrap();
        assert_eq!(applied(&retried), ["cursor", "grok"]);
        assert!(!retried.session_title.sync_native);
        assert_eq!(raw(), latest);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
    }

    #[cfg(unix)]
    #[test]
    fn global_collaboration_style_omits_untouched_custom_text() {
        use crate::config::CollaborationStyle;
        use crate::config_store;
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "global_collaboration_style_omits_untouched_custom_text",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let save = |style, text| {
            save_collaboration_style_sync(None, Some(style), text, None).unwrap();
            config_store::read_raw_strict_at(&path).unwrap()
        };
        for text in [None, Some(String::new())] {
            config_store::write_raw_to(&path, &json!({})).unwrap();
            assert_eq!(
                save(CollaborationStyle::Autonomous, text),
                json!({"general":{"collaborationStyle":"autonomous"}})
            );
        }
        assert_eq!(
            save(CollaborationStyle::Custom, Some(String::new())),
            json!({"general":{"collaborationStyle":"custom","collaborationStyleCustomText":""}})
        );
        let draft = save(CollaborationStyle::Autonomous, Some("draft".into()));
        assert_eq!(draft["general"]["collaborationStyleCustomText"], "draft");
        assert_eq!(save(CollaborationStyle::Autonomous, None), draft);
    }

    #[cfg(unix)]
    #[test]
    fn collaboration_style_changes_and_resets_preserve_unknown_agent_fields() {
        use crate::config::CollaborationStyle;
        use crate::config_store;
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "collaboration_style_changes_and_resets_preserve_unknown_agent_fields",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let config =
            |entry: serde_json::Value| json!({"general":{"agentCollaborationStyles":{"pi":entry}}});
        let raw = || config_store::read_raw_strict_at(&path).unwrap();
        config_store::write_raw_to(&path, &config(json!({"style":"aligned","future":true})))
            .unwrap();
        let save = |style, text| {
            save_collaboration_style_sync(Some("pi".into()), style, text, None).unwrap();
        };
        save(Some(CollaborationStyle::Autonomous), None);
        assert_eq!(raw(), config(json!({"style":"autonomous","future":true})));
        save(None, None);
        assert_eq!(raw(), config(json!({"future":true})));

        save(Some(CollaborationStyle::Custom), Some(String::new()));
        assert_eq!(
            raw(),
            config(json!({"style":"custom","customText":"","future":true}))
        );
        save(None, None);
        assert_eq!(raw(), config(json!({"customText":"","future":true})));

        config_store::write_raw_to(&path, &config(json!({"style":null,"future":true}))).unwrap();
        save(None, None);
        assert_eq!(raw(), config(json!({"future":true})));
    }

    #[cfg(unix)]
    #[test]
    fn collaboration_style_scopes_preserve_preferences_and_carriers() {
        use crate::config::CollaborationStyle;
        use crate::integrations::agent_rules::{self, AgentTarget, Variant};
        use crate::onboarding::testutil;
        use serde_json::json;
        use std::os::unix::fs::MetadataExt;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "collaboration_style_scopes_preserve_preferences_and_carriers",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let raw = || crate::config_store::read_raw_strict_at(&path).unwrap();
        save_collaboration_style_sync(
            None,
            Some(CollaborationStyle::Custom),
            Some("default A".into()),
            None,
        )
        .unwrap();
        let global = json!({"general":{
            "collaborationStyle":"custom","collaborationStyleCustomText":"default A"
        }});
        assert_eq!(raw(), global);
        save_collaboration_style_sync(
            Some("pi".into()),
            Some(CollaborationStyle::Autonomous),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            raw()["general"]["agentCollaborationStyles"]["pi"]["style"],
            "autonomous"
        );
        save_collaboration_style_sync(Some("pi".into()), None, None, None).unwrap();
        assert_eq!(raw(), global);

        agent_rules::install_variant_unlocked(AgentTarget::Cursor, Variant::Cli).unwrap();
        crate::integrations::grok_skill::install().unwrap();
        let codex_file = crate::paths::codex_agents_md();
        std::fs::create_dir_all(codex_file.parent().unwrap()).unwrap();
        std::fs::write(
            &codex_file,
            agent_rules::upsert_block(
                "user instructions\n",
                &crate::prompts::mcp_reference_for(crate::agents::AgentKind::Codex),
            ),
        )
        .unwrap();
        let cursor_file = crate::paths::cursor_rule_file();
        let grok_file = crate::paths::grok_skill_md();
        let cursor_before = std::fs::read(&cursor_file).unwrap();
        let grok_before = std::fs::read(&grok_file).unwrap();
        let protocol_before = crate::prompts::codex_protocol(true, false).needle;
        let codex = save_collaboration_style_sync(
            Some("codex".to_string()),
            Some(CollaborationStyle::Custom),
            Some("codex only".to_string()),
            None,
        )
        .unwrap();
        assert_eq!(codex.results.len(), 1);
        assert!(codex.results[0].applied);
        let protocol_custom = crate::prompts::codex_protocol(true, false).needle;
        assert_ne!(protocol_custom, protocol_before);
        let codex_before = std::fs::read(&codex_file).unwrap();
        assert_eq!(std::fs::read(&cursor_file).unwrap(), cursor_before);
        assert_eq!(std::fs::read(&grok_file).unwrap(), grok_before);
        assert!(String::from_utf8_lossy(&codex_before).contains("codex only"));
        assert!(crate::integrations::codex_protocol::has_legacy_block());

        let saved = save_collaboration_style_sync(
            None,
            Some(CollaborationStyle::Custom),
            Some("default B".to_string()),
            None,
        )
        .unwrap();
        assert!(saved.results.iter().all(|result| result.agent != "codex"));
        assert_eq!(std::fs::read(&codex_file).unwrap(), codex_before);
        assert_eq!(
            crate::prompts::codex_protocol(true, false).needle,
            protocol_custom
        );
        assert!(std::fs::read_to_string(&cursor_file)
            .unwrap()
            .contains("default B"));
        assert!(std::fs::read_to_string(&grok_file)
            .unwrap()
            .contains("default B"));
        save_collaboration_style_sync(Some("codex".to_string()), None, None, None).unwrap();
        let inherited = raw();
        assert_eq!(
            inherited,
            json!({"general":{
                "collaborationStyle":"custom","collaborationStyleCustomText":"default B",
                "agentCollaborationStyles":{"codex":{"customText":"codex only"}}
            }})
        );
        let inode = std::fs::metadata(&path).unwrap().ino();
        let retry = save_collaboration_style_sync(
            Some("codex".into()),
            Some(CollaborationStyle::Custom),
            Some("stale text".into()),
            Some(true),
        )
        .unwrap();
        assert!(retry.results[0].applied);
        assert_eq!(
            retry.general.agent_collaboration_styles["codex"].style,
            None
        );
        assert_eq!(raw(), inherited);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        let config = AppConfig::load_without_secrets();
        assert_eq!(
            config.general.agent_collaboration_styles["codex"]
                .custom_text
                .as_deref(),
            Some("codex only")
        );
        assert!(std::fs::read_to_string(&codex_file)
            .unwrap()
            .contains("default B"));

        let workers: Vec<_> = ["claude", "pi"]
            .into_iter()
            .map(|agent| {
                std::thread::spawn(move || {
                    save_collaboration_style_sync(
                        Some(agent.to_string()),
                        Some(CollaborationStyle::Custom),
                        Some(format!("{agent} text")),
                        None,
                    )
                    .unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let config = AppConfig::load_without_secrets();
        assert_eq!(
            config.general.agent_collaboration_styles["claude"]
                .custom_text
                .as_deref(),
            Some("claude text")
        );
        assert_eq!(
            config.general.agent_collaboration_styles["pi"]
                .custom_text
                .as_deref(),
            Some("pi text")
        );
        let before = std::fs::read(crate::paths::config_file()).unwrap();
        assert!(save_collaboration_style_sync(
            Some("unknown".to_string()),
            Some(CollaborationStyle::Aligned),
            None,
            None
        )
        .is_err());
        assert!(save_collaboration_style_sync(None, None, None, None).is_err());
        assert_eq!(std::fs::read(crate::paths::config_file()).unwrap(), before);

        save_collaboration_style_sync(
            Some("codex".to_string()),
            Some(CollaborationStyle::Custom),
            Some(String::new()),
            None,
        )
        .unwrap();
        assert!(std::fs::read_to_string(&codex_file)
            .unwrap()
            .contains(crate::prompts::default_aligned_collaboration_text()));
        save_collaboration_style_sync(
            Some("grok".to_string()),
            Some(CollaborationStyle::Custom),
            Some("grok only".to_string()),
            None,
        )
        .unwrap();
        assert!(
            get_prompt_sync(Some("mcp".to_string()), Some("grok".to_string()))
                .unwrap()
                .contains("grok only")
        );
        assert!(
            get_prompt_sync(Some("mcp".to_string()), Some("codex".to_string()))
                .unwrap()
                .contains(crate::prompts::default_aligned_collaboration_text())
        );
        save_collaboration_style_sync(Some("grok".to_string()), None, None, None).unwrap();

        // One failed carrier must not prevent the remaining targets from updating.
        std::fs::remove_file(&cursor_file).unwrap();
        std::fs::create_dir(&cursor_file).unwrap();
        let partial = save_collaboration_style_sync(
            None,
            Some(CollaborationStyle::Custom),
            Some("default C".to_string()),
            None,
        )
        .unwrap();
        assert!(partial
            .results
            .iter()
            .any(|result| result.agent == "cursor" && result.error.is_some()));
        assert!(partial
            .results
            .iter()
            .any(|result| result.agent == "grok" && result.applied));
        assert!(std::fs::read_to_string(&grok_file)
            .unwrap()
            .contains("default C"));
        std::fs::remove_dir(&cursor_file).unwrap();
        let retry =
            save_collaboration_style_sync(Some("cursor".to_string()), None, None, Some(true))
                .unwrap();
        assert!(retry.results[0].applied);
        save_collaboration_style_sync(None, Some(CollaborationStyle::Aligned), None, None).unwrap();
        let draft_only = save_collaboration_style_sync(
            None,
            Some(CollaborationStyle::Aligned),
            Some("future draft".to_string()),
            None,
        )
        .unwrap();
        assert!(draft_only.results.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn collaboration_style_apply_skips_antigravity_when_its_status_is_unreadable() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        const CHILD: &str = "ASKHUMAN_TEST_STYLE_APPLY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            // Keep the child HOME free of temporary-root aliases such as macOS /var.
            let root_path = root.path().canonicalize().unwrap();
            let state = root_path.join("state");
            std::fs::create_dir(&state).unwrap();
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
            // A linked `~/.gemini` is refused by the strict Antigravity status read.
            std::fs::create_dir(root_path.join("elsewhere")).unwrap();
            symlink(root_path.join("elsewhere"), root_path.join(".gemini")).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "commands::tests::collaboration_style_apply_skips_antigravity_when_its_status_is_unreadable",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("HOME", &root_path)
                // The child's own sandbox replaces any inherited target, which would pin its
                // paths to the real account.
                .env(
                    crate::development::routing::TARGET_ENV,
                    crate::development::testkit::isolated_target_json(&state),
                )
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(
                result.status.success(),
                "stdout: {}\nstderr: {stderr}",
                String::from_utf8_lossy(&result.stdout)
            );
            assert!(stderr.contains("skipped Antigravity"), "stderr: {stderr}");
            return;
        }
        assert!(agent_mode::antigravity_status().is_err());
        collaboration_style_apply_integrations().unwrap();
    }

    #[test]
    fn fork_source_rejects_desktop_origin_at_selection_and_submission() {
        let snapshot = serde_json::json!([{
            "sessionId":"desktop", "terminal":"codex-app", "kind":"codex",
            "state":"idle", "desktop":{"connected":false}
        }]);
        for active_only in [true, false] {
            assert_eq!(
                fork_task_source(&snapshot, "desktop", active_only)
                    .err()
                    .as_deref(),
                Some("Desktop sessions cannot be forked in a terminal")
            );
        }
    }

    #[test]
    fn agent_mode_status_does_not_probe_agent_cli() {
        crate::integrations::agent_launch::with_binary_probe_test_state(|| {
            crate::integrations::agent_launch::participate_in_binary_probe_test();
            let status = agent_mode_status_sync("pi").unwrap();
            assert_eq!(status.agent_version, None);
            assert_eq!(status.minimum_version, None);
            assert!(status.version_supported);
            assert_eq!(
                crate::integrations::agent_launch::binary_probe_test_count(),
                0
            );
        });
    }

    fn workspace(path: &str, pinned: bool, hidden: bool) -> crate::agents::workspaces::Workspace {
        crate::agents::workspaces::Workspace {
            path: path.to_string(),
            label: path.rsplit('/').next().unwrap_or(path).to_string(),
            last_used_at: 0,
            agents: Vec::new(),
            pinned,
            hidden,
        }
    }

    #[test]
    fn pending_groups_skip_empty_queues_and_sort_by_key() {
        let entry = |id: &str| crate::todos::TodoEntry {
            id: id.to_string(),
            text: format!("todo {id}"),
            created_at_ms: 1,
            agent_kind: None,
            attachments: Vec::new(),
            ..Default::default()
        };
        let mut all = std::collections::HashMap::new();
        all.insert("/b".to_string(), vec![entry("b1"), entry("b2")]);
        all.insert("/empty".to_string(), Vec::new());
        all.insert("/a".to_string(), vec![entry("a1")]);

        let groups = pending_groups(all);

        let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["/a", "/b"]);
        assert_eq!(groups[1].entries.len(), 2);
        assert_eq!(groups[1].entries[0].id, "b1");
    }

    #[test]
    fn pasted_image_names_are_unique_and_strip_path_components() {
        let image = |filename: Option<&str>| crate::models::ImageAttachment {
            data: "data:image/png;base64,aGVsbG8=".to_string(),
            media_type: "image/png".to_string(),
            filename: filename.map(str::to_string),
        };
        let images = normalize_pasted_image_filenames(vec![
            image(Some("/tmp/capture.png")),
            image(Some("capture.png")),
            image(Some("  ")),
            image(None),
        ]);
        assert_eq!(images[0].filename.as_deref(), Some("1-capture.png"));
        assert_eq!(images[1].filename.as_deref(), Some("2-capture.png"));
        assert_eq!(images[2].filename, None);
        assert_eq!(images[3].filename, None);
    }

    #[test]
    fn pasted_image_validation_allows_empty_drafts_and_rejects_invalid_payloads() {
        let image = crate::models::ImageAttachment {
            data: "data:image/png;base64,aGVsbG8=".to_string(),
            media_type: "image/png".to_string(),
            filename: Some("capture.png".to_string()),
        };
        assert!(validate_pasted_images(&[]).is_ok());
        let at_limit = vec![image.clone(); crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO];
        assert!(validate_pasted_images(&at_limit).is_ok());
        let over_limit = vec![image.clone(); crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO + 1];
        assert!(validate_pasted_images(&over_limit).is_err());

        let mut invalid_media = image;
        invalid_media.media_type = "application/octet-stream".to_string();
        assert!(validate_pasted_images(&[invalid_media]).is_err());
    }

    #[tokio::test]
    async fn interject_attachments_reference_files_and_materialize_clipboard_images_temporarily() {
        let source_dir = tempfile::tempdir().unwrap();
        let source = source_dir.path().join("notes.txt");
        std::fs::write(&source, b"hello").unwrap();
        let image = crate::models::ImageAttachment {
            data: "data:image/png;base64,aGVsbG8=".to_string(),
            media_type: "image/png".to_string(),
            filename: Some("capture.png".to_string()),
        };

        let attachments =
            prepare_interject_attachments(vec![source.to_string_lossy().into_owned()], vec![image])
                .await
                .unwrap();

        assert_eq!(attachments.len(), 2);
        assert_eq!(
            attachments[0].path,
            std::fs::canonicalize(&source).unwrap().to_string_lossy()
        );
        assert!(std::path::Path::new(&attachments[1].path).is_file());
        assert!(attachments[1].is_image);
        let request_dir = std::path::Path::new(&attachments[1].path)
            .parent()
            .and_then(std::path::Path::parent)
            .unwrap();
        assert!(request_dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("interject-"));
        let _ = std::fs::remove_dir_all(request_dir);
    }

    #[tokio::test]
    async fn interject_attachments_reject_non_image_clipboard_payloads() {
        let payload = crate::models::ImageAttachment {
            data: "aGVsbG8=".to_string(),
            media_type: "application/octet-stream".to_string(),
            filename: Some("payload.bin".to_string()),
        };
        let error = prepare_interject_attachments(Vec::new(), vec![payload])
            .await
            .unwrap_err();
        assert!(error.contains("must be an image"));
    }

    /// spec gui-agent-task-launch §4：workspace 顺序保持索引序在前，待办独有项目排后；
    /// 按路径去重；hidden 与不存在目录被过滤。
    #[test]
    fn new_task_projects_order_dedup_and_filters() {
        let root = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir.to_string_lossy().to_string()
        };
        let a = make("a");
        let b = make("b");
        let c = make("c");
        let gone = root.path().join("gone").to_string_lossy().to_string();

        let out = build_new_task_projects(
            vec![
                workspace(&b, true, false),
                workspace(&a, false, false),
                workspace(&c, false, true),     // hidden → 不列
                workspace(&gone, false, false), // 不存在 → 不列
            ],
            vec![a.clone(), c.clone(), gone.clone(), c.clone()],
        );
        let paths: Vec<_> = out.iter().map(|p| p.path.as_str()).collect();
        // workspace 段保持传入顺序（b 置顶在前来自索引排序）；a 在待办段去重；
        // c 虽为 hidden workspace，但有待办 → 以待办项目身份列出（且 dedup 一次）。
        assert_eq!(paths, vec![b.as_str(), a.as_str(), c.as_str()]);
        assert_eq!(out[0].source, "workspace");
        assert!(out[0].pinned);
        assert_eq!(out[2].source, "todos");
    }

    /// spec gui-agent-task-launch §2.5：非法入参（未知 agent / 未消解权限 / NUL）在任何
    /// 副作用（record 落盘 / Terminal / 出队 / 活跃槽）之前拒绝。
    #[tokio::test]
    async fn new_task_launch_rejects_invalid_input_before_side_effects() {
        let launch = |kind: &str, permission: &str, task: &str| {
            new_task_launch(
                "/tmp".to_string(),
                kind.to_string(),
                permission.to_string(),
                task.to_string(),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
        };
        let err = launch("nope", "yolo", "task").await.unwrap_err();
        assert!(err.contains("unknown agent kind"));
        // 前端 ask 模式未选择时不应提交；后端仍兜底拒绝空/未知权限。
        let err = launch("claude", "ask", "task").await.unwrap_err();
        assert!(err.contains("permission"));
        let err = launch("claude", "yolo", "bad\0task").await.unwrap_err();
        assert!(err.contains("NUL"));
        let err = launch("pi", "yolo", "task").await.unwrap_err();
        assert!(err.contains("Pi"));
    }

    #[tokio::test]
    async fn local_terminal_workspace_trust_auto_grants_only_clean_yolo_directories() {
        use crate::agents::AgentKind;
        use crate::integrations::workspace_trust::{self, TrustRoots};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/container");
        let dirty = home.join("work/dirty");
        std::fs::create_dir_all(clean.join("sub")).unwrap();
        std::fs::write(clean.join("BRIEF.md"), "# Local task\n").unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(dirty.join(".codex")).unwrap();
        let roots = TrustRoots::under(&dir.path().join("trust-home")).with_home(home);
        let clean_canon = clean.canonicalize().unwrap();
        let dirty_canon = dirty.canonicalize().unwrap();

        let prompts = Arc::new(AtomicUsize::new(0));
        let run = |kind: AgentKind, cwd: &std::path::Path, yolo: bool| {
            let roots = roots.clone();
            let prompts = Arc::clone(&prompts);
            let cwd = cwd.to_path_buf();
            async move {
                resolve_local_terminal_workspace_trust_with(
                    kind,
                    cwd,
                    yolo,
                    AppConfig::default(),
                    Some(roots),
                    move |_task| async move {
                        prompts.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                )
                .await
            }
        };

        // Non-YOLO on the clean directory still prompts and declines without writing trust.
        assert_eq!(
            run(AgentKind::Codex, &clean_canon, false).await,
            Err("workspaceTrustDeclined".into())
        );
        assert_eq!(prompts.load(Ordering::SeqCst), 1);
        assert!(!workspace_trust::is_trusted_with_roots(
            AgentKind::Codex,
            &clean_canon,
            &roots
        ));

        // YOLO on a directory containing `.codex` still prompts and declines.
        assert_eq!(
            run(AgentKind::Codex, &dirty_canon, true).await,
            Err("workspaceTrustDeclined".into())
        );
        assert_eq!(prompts.load(Ordering::SeqCst), 2);
        assert!(!workspace_trust::is_trusted_with_roots(
            AgentKind::Codex,
            &dirty_canon,
            &roots
        ));

        // YOLO on the clean directory auto-grants without prompting across supported agents.
        for kind in [
            AgentKind::Antigravity,
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Grok,
            AgentKind::Pi,
        ] {
            let before = prompts.load(Ordering::SeqCst);
            let approve_flag = run(kind, &clean_canon, true).await.unwrap();
            assert_eq!(prompts.load(Ordering::SeqCst), before);
            assert_eq!(approve_flag, kind == AgentKind::Pi);
            assert!(workspace_trust::is_trusted_with_roots(
                kind,
                &clean_canon,
                &roots
            ));
        }
    }

    #[tokio::test]
    async fn new_task_launch_validates_body_and_skill_names_before_launch() {
        let fixture = tempfile::tempdir().unwrap();
        let launch = |task: String, skills: Option<Vec<String>>| {
            new_task_launch(
                fixture
                    .path()
                    .join("missing")
                    .to_string_lossy()
                    .into_owned(),
                "claude".into(),
                "agent-default".into(),
                task,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                skills,
                None,
                None,
                None,
            )
        };
        assert_eq!(
            launch("".into(), None).await,
            Err("Task must not be empty".into())
        );
        assert_eq!(
            launch("👋".repeat(3001), Some(vec!["review".into()])).await,
            Err("Task exceeds 3000 characters".into())
        );
        assert_eq!(
            launch("".into(), Some(vec!["review".into()])).await,
            Err("skillUnavailable".into())
        );
    }

    #[tokio::test]
    async fn task_and_fork_launch_validate_attachments_before_side_effects() {
        let non_image = vec![crate::models::ImageAttachment {
            data: "data:text/plain;base64,aGk=".into(),
            media_type: "text/plain".into(),
            filename: Some("note.txt".into()),
        }];
        let err = new_task_launch(
            "/tmp".into(),
            "claude".into(),
            "agent-default".into(),
            "check attachment".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(non_image.clone()),
        )
        .await
        .unwrap_err();
        assert!(err.contains("image"), "{err}");

        let too_many: Vec<String> = (0..=crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO)
            .map(|i| format!("/tmp/file-{i}.txt"))
            .collect();
        let err = fork_task_launch(
            "sess-1".into(),
            "agent-default".into(),
            "fork with files".into(),
            Some(too_many),
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("at most"), "{err}");

        let err = fork_task_launch(
            "sess-1".into(),
            "agent-default".into(),
            "fork with non-image".into(),
            None,
            Some(non_image),
        )
        .await
        .unwrap_err();
        assert!(err.contains("image"), "{err}");
    }

    #[test]
    fn prepare_and_merge_task_attachments_dedup_and_clean_up() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.txt");
        std::fs::write(&file, b"hello").unwrap();
        let path = file.to_string_lossy().into_owned();
        let png = crate::models::ImageAttachment {
            data: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=".into(),
            media_type: "image/png".into(),
            filename: Some("clip.png".into()),
        };
        let prepared = prepare_task_attachments(
            &[path.clone(), path.clone()],
            vec![png.clone()],
            "task-test",
            None,
            &[],
        )
        .unwrap();
        assert_eq!(prepared.files.len(), 2);
        let temp_dir = prepared.temp_dir.clone().expect("pasted image temp dir");
        assert!(temp_dir.exists());

        let mut merged = vec![prepared.files[0].clone()];
        merge_task_files(&mut merged, prepared.files.clone()).unwrap();
        assert_eq!(merged.len(), 2);

        prepared.cleanup();
        assert!(!temp_dir.exists());

        // Desktop retries reuse operation_id and must produce identical deterministic paths.
        let op_id = uuid::Uuid::new_v4().to_string();
        let first = prepare_task_attachments(
            std::slice::from_ref(&path),
            vec![png.clone()],
            "task-test",
            Some(&op_id),
            &[],
        )
        .unwrap();
        let second = prepare_task_attachments(
            std::slice::from_ref(&path),
            vec![png],
            "task-test",
            Some(&op_id),
            &[],
        )
        .unwrap();
        assert_eq!(first.files, second.files);
        assert!(first.temp_dir.is_none());
        let _ = std::fs::remove_dir_all(crate::paths::request_temp_dir(&op_id));
    }

    fn title_request(
        token: &str,
        agent_kind: &str,
        session_id: &str,
    ) -> HistorySessionTitleRequest {
        HistorySessionTitleRequest {
            token: token.to_string(),
            agent_kind: agent_kind.to_string(),
            session_id: session_id.to_string(),
        }
    }

    #[test]
    fn history_title_batch_reuses_explicit_snapshot_and_thread_database() {
        use crate::agents::session_titles;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state_1.sqlite");
        let config = crate::codex_desktop::Config {
            codex_home: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, name TEXT, title TEXT);
             INSERT INTO threads VALUES ('a', 'Baseline', 'First'), ('b', 'Renamed', 'Second'), ('c', '', '  Third  request ');",
        ).unwrap();
        drop(db);
        session_titles::with_test_file(&root.path().join("titles.json"), || {
            for id in ["a", "b"] {
                session_titles::set_with_baseline(
                    AgentKind::Codex,
                    id,
                    "Original",
                    Some("Baseline"),
                )
                .unwrap();
            }
            let resolve = history_title_resolver(&config);
            assert_eq!(resolve(AgentKind::Codex, "a").as_deref(), Some("Original"));
            // The open handle still serves later rows after the database leaves discovery.
            #[cfg(unix)]
            std::fs::rename(&path, root.path().join("old.sqlite")).unwrap();
            session_titles::set_with_baseline(AgentKind::Codex, "a", "Changed", Some("Baseline"))
                .unwrap();
            assert_eq!(resolve(AgentKind::Codex, "a").as_deref(), Some("Original"));
            assert_eq!(resolve(AgentKind::Codex, "b").as_deref(), Some("Renamed"));
            assert_eq!(
                resolve(AgentKind::Codex, "c").as_deref(),
                Some("Third request")
            );
            assert_eq!(resolve(AgentKind::Codex, "../a"), None);
        });
    }

    #[test]
    fn history_title_batch_misses_use_rollouts_without_reopening_sources() {
        use crate::agents::{session_paths, session_titles};
        let root = tempfile::tempdir().unwrap();
        let config = crate::codex_desktop::Config {
            codex_home: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let kind = AgentKind::Codex;
        for id in ["batch-first", "batch-explicit", "batch-thread"] {
            let path = root.path().join(format!("rollout-{id}.jsonl"));
            std::fs::write(
                &path,
                r#"{"type":"event_msg","payload":{"type":"user_message","message":"First request"}}"#,
            )
            .unwrap();
            session_paths::register(kind, id, &path.to_string_lossy(), None).unwrap();
        }
        session_titles::with_test_file(&root.path().join("titles.json"), || {
            let resolve = history_title_resolver(&config);
            assert_eq!(
                resolve(kind, "batch-first").as_deref(),
                Some("First request")
            );

            // Both sources appear after the first lookup. Only the next batch may see them.
            session_titles::set_with_baseline(kind, "batch-explicit", "New explicit", None)
                .unwrap();
            let db = rusqlite::Connection::open(root.path().join("state_1.sqlite")).unwrap();
            db.execute_batch(
                "CREATE TABLE threads(id TEXT PRIMARY KEY, title TEXT);
                 INSERT INTO threads VALUES ('batch-thread', 'New thread');",
            )
            .unwrap();
            for id in ["batch-explicit", "batch-thread"] {
                assert_eq!(resolve(kind, id).as_deref(), Some("First request"));
            }
            let next = history_title_resolver(&config);
            assert_eq!(
                next(kind, "batch-explicit").as_deref(),
                Some("New explicit")
            );
            assert_eq!(next(kind, "batch-thread").as_deref(), Some("New thread"));
        });
    }

    #[test]
    fn history_title_batch_validates_deduplicates_and_caches() {
        let now = Instant::now();
        let cache = std::sync::Mutex::new(HistoryTitleCache::default());
        let mut calls = 0;
        let output = resolve_history_session_titles_with(
            vec![
                title_request("a", "codex", "s1"),
                title_request("a", "codex", "s1"), // duplicate token
                title_request("b", "codex", "s1"), // same lookup, distinct token
                title_request("bad", "unknown", "s2"),
                title_request("empty", "cursor", "  "),
            ],
            now,
            false,
            None,
            &cache,
            |_, _| {
                calls += 1;
                Some("  Session title  ".to_string())
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(
            output,
            vec![
                HistorySessionTitleResult {
                    token: "a".into(),
                    title: "Session title".into(),
                },
                HistorySessionTitleResult {
                    token: "b".into(),
                    title: "Session title".into(),
                },
            ]
        );

        let cached = resolve_history_session_titles_with(
            vec![title_request("c", "codex", "s1")],
            now + Duration::from_secs(1),
            false,
            None,
            &cache,
            |_, _| panic!("fresh cache entry should be reused"),
        );
        assert_eq!(cached[0].title, "Session title");
    }

    #[test]
    fn history_title_resolver_runs_unlocked_and_cannot_overwrite_a_newer_refresh() {
        let now = Instant::now();
        let cache = std::sync::Mutex::new(HistoryTitleCache::default());
        let batch = || vec![title_request("a", "codex", "s")];
        let first =
            resolve_history_session_titles_with(batch(), now, false, None, &cache, |_, _| {
                assert!(cache.try_lock().is_ok());
                resolve_history_session_titles_with(
                    batch(),
                    now + Duration::from_secs(1),
                    true,
                    None,
                    &cache,
                    |_, _| Some("New".into()),
                );
                Some("Old".into())
            });
        assert_eq!(first[0].title, "Old");
        let cached = resolve_history_session_titles_with(
            batch(),
            now + Duration::from_secs(2),
            false,
            None,
            &cache,
            |_, _| panic!("newer refresh should still be cached"),
        );
        assert_eq!(cached[0].title, "New");
    }

    #[test]
    fn force_and_explicit_stamp_change_invalidate_history_title_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");
        let now = Instant::now();
        let cache = std::sync::Mutex::new(HistoryTitleCache::default());

        let initial = resolve_history_session_titles_with(
            vec![title_request("a", "codex", "s1")],
            now,
            false,
            None,
            &cache,
            |_, _| Some("Old title".into()),
        );
        assert_eq!(initial[0].title, "Old title");

        // Force refresh bypasses the TTL and deduplicates within the same batch.
        let mut force_calls = 0;
        let forced = resolve_history_session_titles_with(
            vec![
                title_request("a", "codex", "s1"),
                title_request("b", "codex", "s1"),
            ],
            now + Duration::from_secs(1),
            true,
            None,
            &cache,
            |_, _| {
                force_calls += 1;
                Some("Renamed natively".into())
            },
        );
        assert_eq!(force_calls, 1);
        assert_eq!(forced.len(), 2);
        assert_eq!(forced[0].title, "Renamed natively");
        assert_eq!(forced[1].title, "Renamed natively");

        // A change in the explicit session-titles file stamp clears stale entries even with force=false.
        std::fs::write(&store, "{}").unwrap();
        let stamp_after = crate::agents::session_titles::with_test_file(&store, || {
            crate::agents::session_titles::current_stamp()
        });
        assert!(stamp_after.is_some());
        let after_stamp = resolve_history_session_titles_with(
            vec![title_request("a", "codex", "s1")],
            now + Duration::from_secs(2),
            false,
            stamp_after,
            &cache,
            |_, _| Some("Explicit override".into()),
        );
        assert_eq!(after_stamp[0].title, "Explicit override");

        // A slow batch that saw the earlier missing file must not invalidate this newer stamp.
        let late = resolve_history_session_titles_with(
            vec![title_request("late", "codex", "s1")],
            now + Duration::from_secs(1),
            false,
            None,
            &cache,
            |_, _| panic!("older stamp cleared the refreshed entry"),
        );
        assert_eq!(late[0].title, "Explicit override");
        assert!(cache.lock().unwrap().explicit_stamp.is_some());
    }

    #[test]
    fn history_title_timelines_validate_deduplicate_and_skip_sessions_without_titles() {
        use crate::agents::title_history::{TitlePeriod, TitleSource};
        let period = |title: &str| TitlePeriod {
            title: title.into(),
            src: TitleSource::Agent,
            from_ms: 1,
            to_ms: None,
            requests: None,
        };
        let mut asked = Vec::new();
        let output = resolve_history_title_timelines_with(
            vec![
                title_request("a", "Codex", " s1 "),
                title_request("a", "codex", "s1"), // duplicate token
                title_request("none", "claude", "s2"),
                title_request("bad", "unknown", "s3"),
                title_request("empty", "cursor", "  "),
            ],
            |sessions| {
                asked = sessions.to_vec();
                vec![vec![period("One")], Vec::new()]
            },
        );
        assert_eq!(
            asked,
            vec![
                ("codex".to_string(), "s1".to_string()),
                ("claude".to_string(), "s2".to_string())
            ]
        );
        assert_eq!(
            output,
            vec![HistoryTitleTimelineResult {
                token: "a".into(),
                periods: vec![period("One")],
            }]
        );
    }

    #[test]
    fn missing_history_title_is_retried_after_short_ttl() {
        let now = Instant::now();
        let cache = std::sync::Mutex::new(HistoryTitleCache::default());
        let missing = resolve_history_session_titles_with(
            vec![title_request("a", "cursor", "s")],
            now,
            false,
            None,
            &cache,
            |_, _| None,
        );
        assert!(missing.is_empty());

        let found = resolve_history_session_titles_with(
            vec![title_request("a", "cursor", "s")],
            now + HISTORY_TITLE_MISS_TTL + Duration::from_secs(1),
            false,
            None,
            &cache,
            |_, _| Some("Now available".into()),
        );
        assert_eq!(found[0].title, "Now available");
    }

    #[test]
    fn popup_history_target_prefers_native_session_then_project_scoped_mcp() {
        assert_eq!(
            history_open_target("/p", Some("codex"), Some("session"), Some("instance")),
            Some(crate::gui_host::HistoryOpenTarget::Agent {
                agent_kind: "codex".into(),
                session_id: "session".into(),
                from_ms: None,
                to_ms: None,
            })
        );
        assert_eq!(
            history_open_target("/p", None, Some("orphan"), Some("instance")),
            Some(crate::gui_host::HistoryOpenTarget::Mcp {
                project: "/p".into(),
                instance_id: "instance".into(),
            })
        );
        assert!(history_open_target("", None, None, Some("instance")).is_none());
        assert!(history_open_target("/p", Some("codex"), None, None).is_none());
    }

    #[test]
    fn attachments_exist_answers_per_path_in_the_order_asked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
        // A file, a file that was cleaned up, a folder (still there) and an empty path (nothing to find).
        assert_eq!(
            local_attachments_exist(vec![
                text(&file),
                text(&dir.path().join("gone.png")),
                text(dir.path()),
                String::new(),
            ]),
            vec![true, false, true, false]
        );
        assert!(local_attachments_exist(Vec::new()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn attachments_exist_keeps_a_file_it_was_not_allowed_to_look_at() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let file = locked.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let answer = local_attachments_exist(vec![file.to_string_lossy().into_owned()]);
        // Restore before asserting so the temporary folder can be removed even when the assertion fails.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(answer, vec![true]);
    }
}

#[tauri::command]
pub async fn codex_launch_status(
    force: Option<bool>,
) -> Result<crate::codex_desktop::LaunchStatus, String> {
    tokio::task::spawn_blocking(move || crate::codex_desktop::launch_status(force.unwrap_or(false)))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn codex_desktop(
    operation: crate::codex_desktop::Operation,
) -> Result<serde_json::Value, String> {
    crate::client::codex_desktop(operation).await
}

/// Where a new Cursor task would run now: the CLI, or Cursor's Agents window.
#[tauri::command]
pub async fn cursor_launch_status(
    force: Option<bool>,
) -> Result<crate::cursor_desktop::LaunchStatus, String> {
    tokio::task::spawn_blocking(move || {
        crate::cursor_desktop::launch_status(force.unwrap_or(false))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Where a new Antigravity task would run now: the App through a sidecar, or `agy` in a terminal.
#[tauri::command]
pub async fn antigravity_launch_status(
    force: Option<bool>,
) -> Result<crate::antigravity_desktop::LaunchStatus, String> {
    tokio::task::spawn_blocking(move || {
        crate::antigravity_desktop::launch_status(force.unwrap_or(false))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Where a new DeepSeek Harness task would run now: a host that is already running, or
/// `dsh web` in a terminal.
#[tauri::command]
pub async fn dsh_launch_status(
    force: Option<bool>,
) -> Result<crate::dsh_host::LaunchStatus, String> {
    tokio::task::spawn_blocking(move || crate::dsh_host::launch_status(force.unwrap_or(false)))
        .await
        .map_err(|e| e.to_string())
}

/// What Settings does with the sidecars AskHuman keeps for the Antigravity App: list them, remove
/// one or all, change the rules a whitelisted one has.
#[tauri::command]
pub async fn antigravity_desktop(
    operation: crate::antigravity_desktop::Operation,
) -> Result<serde_json::Value, String> {
    crate::client::antigravity_desktop(operation).await
}

#[tauri::command]
pub async fn cursor_desktop_status() -> crate::cursor_desktop::Status {
    tokio::task::spawn_blocking(move || {
        let config = AppConfig::load_without_secrets();
        crate::cursor_desktop::status(&config.cursor_desktop)
    })
    .await
    .inspect_err(|e| eprintln!("[askhuman] cursor_desktop_status worker failed: {e}"))
    .unwrap_or_default()
}

/// Materialize composer files before assigning a stable native send operation.
#[tauri::command]
pub async fn codex_desktop_attachments(
    file_paths: Vec<String>,
    pasted_images: Vec<crate::models::ImageAttachment>,
) -> Result<Vec<String>, String> {
    Ok(prepare_interject_attachments(file_paths, pasted_images)
        .await?
        .into_iter()
        .map(|f| f.path)
        .collect())
}

#[cfg(test)]
mod open_and_image_security_tests {
    use super::*;

    #[test]
    fn unc_detection_catches_network_paths_but_allows_local_verbatim_drives() {
        assert!(is_unc_path(r"\\server\share\a.png"));
        assert!(is_unc_path("//server/share/a.png"));
        assert!(is_unc_path(r"/\server\share\a.png"));
        assert!(is_unc_path(r"\/server/share/a.png"));
        assert!(is_unc_path(r"\\?\UNC\server\share\a.png"));
        assert!(is_unc_path(r"\\?\UNC/server/share/a.png"));
        assert!(is_unc_path(r"\\?\GLOBALROOT\Device\Mup\server\share"));
        // Multi-byte UTF-8 crossing byte index 4 must not panic.
        assert!(is_unc_path(r"\\?\中文"));
        assert!(!is_unc_path(r"\\?\C:\Users\me\a.png"));
        assert!(!is_unc_path(r"\\?\C:/Users/me/a.png"));
        assert!(!is_unc_path("/Users/me/a.png"));
        assert!(!is_unc_path(r"C:\Users\me\a.png"));
    }

    #[test]
    fn classify_open_target_enforces_schemes_and_reveals_executables() {
        assert_eq!(
            classify_open_target("https://example.com/a?x=1&y=2").unwrap(),
            OpenTarget::Url("https://example.com/a?x=1&y=2".into())
        );
        assert_eq!(
            classify_open_target("mailto:dev@example.com").unwrap(),
            OpenTarget::Url("mailto:dev@example.com".into())
        );
        assert_eq!(
            classify_open_target("/tmp/report.pdf").unwrap(),
            OpenTarget::File("/tmp/report.pdf".into())
        );
        assert_eq!(
            classify_open_target(r"C:\Users\me\report.pdf").unwrap(),
            OpenTarget::File(r"C:\Users\me\report.pdf".into())
        );
        // Executables, bundles, and scripts must reveal instead of executing directly.
        for dangerous in [
            "/Applications/Calculator.app",
            "/Applications/Calculator.app/",
            "/tmp/evil.command",
            "/tmp/evil.sh",
            "/tmp/evil.dmg",
            r"C:\Temp\evil.exe",
            r"C:\Temp\evil.bat",
            r"C:\Temp\evil.ps1",
            r"C:\Temp\evil.lnk",
        ] {
            assert!(
                matches!(classify_open_target(dangerous), Ok(OpenTarget::Reveal(_))),
                "{dangerous} should reveal rather than execute"
            );
        }
        // Dangerous schemes, UNC paths, flag-like paths, and control chars are rejected.
        for blocked in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "smb://evil.example/share",
            "ms-msdt:/id PCWDiagnostic",
            r"\\evil\share\file.pdf",
            "//evil/share/file.pdf",
            "-a Safari",
            "/tmp/bad\npath.pdf",
        ] {
            assert!(
                classify_open_target(blocked).is_err(),
                "{blocked} should be rejected"
            );
        }
    }

    #[test]
    fn image_data_url_rejects_non_image_and_unc_paths() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("id_rsa");
        std::fs::write(&secret, b"PRIVATE KEY").unwrap();
        let err = image_data_url(secret.to_str().unwrap()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        let unc_err = image_data_url(r"\\evil\share\pic.png").unwrap_err();
        assert_eq!(unc_err.kind(), std::io::ErrorKind::InvalidInput);

        let png = dir.path().join("ok.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap();
        let url = image_data_url(png.to_str().unwrap()).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
    }
}
