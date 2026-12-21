//! 统一 GUI 宿主进程的「自有 IPC」协议与客户端（spec D2/D3/D13）。
//!
//! 宿主进程（`AskHuman --gui-host`）单实例承载托盘图标 + 设置/历史/待办/Agent 窗口。它另起一条
//! **与 daemon 解耦**的本地 IPC endpoint（Unix socket / Windows named pipe），接收来自 CLI（`--settings`
//! /`--history`/`--todos`/`agents monitor`）与弹窗导航按钮的「打开窗口」请求，从而保证每类窗口全局唯一。
//!
//! 传输复用 `ipc::codec` 的 NDJSON 编解码；协议见 `HostMsg`。客户端入口为 `host_open`。
//! 宿主侧的监听 / 窗口管理 / 托盘逻辑见 `app::gui_host`。

use serde::{Deserialize, Serialize};

/// 要打开的窗口类型。
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum WindowKind {
    Settings,
    History,
    Agents,
    /// 插话 composer（spec agent-interject D7）：每 session 全局唯一，`OpenWindow.session` 必填。
    Interject,
    /// 项目待办窗口（spec todo-whats-next D9）：全局唯一；`project` 为预选项目 key（可空）。
    Todos,
    /// 「新建 Agent 任务」窗口（spec gui-agent-task-launch）：全局唯一；
    /// `project` 为预选项目 key、`todo` 为预选待办 id（均可空）。
    NewTask,
    /// Native session Fork form; global singleton retargeted by `session`.
    ForkTask,
    /// The setup wizard (docs/specs/onboarding.md): global singleton; `project` carries the page
    /// to show (`agents` | `remote` | `done`, optional).
    Setup,
}

/// Exact reply-history filter requested by a popup. Native Agent sessions are globally scoped;
/// MCP fallbacks include their project because one process id is only a weak partition.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryOpenTarget {
    /// One native Agent session, optionally only the stretch in which one of its titles was in
    /// force (`from_ms` up to `to_ms`; no end means the title still in force).
    Agent {
        agent_kind: String,
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_ms: Option<i64>,
    },
    Mcp {
        project: String,
        instance_id: String,
    },
    /// Every reply of one channel, across projects: the away-mode "view the record" link
    /// (channel `away` / `mute`, `docs/specs/special-replies.md` D13).
    Channel { channel: String },
}

/// Initial or retargeting request consumed by the history window.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HistoryOpenRequest {
    pub all: bool,
    pub project: Option<String>,
    pub target: Option<HistoryOpenTarget>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetWindow {
    pub kind: WindowKind,
    pub target_host: String,
    pub session: Option<String>,
    pub project: Option<String>,
    pub todo: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum TargetWindowError {
    #[error("this desktop cannot open a remote task or interject composer")]
    RemoteComposerUnavailable,
    #[error("invalid target window")]
    InvalidTarget,
    #[error("could not open the target window")]
    OpenFailed,
}

impl TargetWindow {
    pub fn validate(&self) -> Result<(), TargetWindowError> {
        if self.target_host.is_empty() {
            return Err(TargetWindowError::InvalidTarget);
        }
        match self.kind {
            WindowKind::Agents => Ok(()),
            WindowKind::Interject if self.session.is_none() => {
                Err(TargetWindowError::InvalidTarget)
            }
            WindowKind::Interject | WindowKind::NewTask => Ok(()),
            _ => Err(TargetWindowError::InvalidTarget),
        }
    }
}

/// CLI / 弹窗 → 宿主 的消息。
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostMsg {
    OpenWindowV7(TargetWindow),
    OpenWindowRejectedV7 {
        reason: TargetWindowError,
    },
    OpenWindowAcceptedV7 {
        protocol_version: u32,
    },
    /// 打开（或聚焦已存在的）指定窗口。`all` 仅历史窗口使用（默认展示全部项目）；
    /// `project` 按窗口类型复用：历史窗口=调用方项目 key（空串=未知项目，宿主里的历史窗口
    /// 默认过滤到该项目而非宿主自身 cwd）；设置窗口=初始定位 tab（如 "channel"）。
    /// `session` 用于 Agent 窗口预选或插话窗口唯一键；`agent`/`cwd` 仅插话窗口使用：
    /// Agent family and working directory. `todo` preselects a todo in Todos or NewTask.
    /// 旧宿主忽略未知字段（serde default 兼容）。
    OpenWindow {
        kind: WindowKind,
        #[serde(default)]
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        todo: Option<String>,
        /// Popup-originated reply-history target. Other window kinds ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history_target: Option<HistoryOpenTarget>,
        /// History and Todos only: open the window as its reader left it (it restores its own
        /// memory) instead of scoped to a project or session, and only bring an open one forward.
        /// An older host ignores it and opens the neutral window.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
    },
    /// 探活（保留；当前 `host_open` 不依赖回包）。
    Ping,
    /// Reload `config.json` immediately after Settings writes it in another process.
    ReloadConfig,
    /// Close an open standalone Settings window when embedded Settings takes over.
    CloseSettings,
    /// Launch a local Settings test popup from GUI Host so it outlives a retiring popup host.
    OpenTestPopup,
    /// Query the live screen rect of the status bar icon (if visible) without starting GUI Host.
    QueryTrayRect,
    /// Reply carrying the live status bar icon rect in global top-down logical points.
    TrayRect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<TrayIconRect>,
    },
    /// 请求宿主退出（mode→off 时可由设置/守护进程触发）。
    Shutdown,
}

/// Live macOS status bar icon bounds and its hosting screen frame, both in global top-down
/// logical points (origin at the top-left of the primary display).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayIconRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub screen_x: f64,
    pub screen_y: f64,
    pub screen_width: f64,
    pub screen_height: f64,
}

/// 插话窗口的额外参数（session 必填；agent/cwd 用于头部展示）。
#[derive(Clone, Debug)]
pub struct InterjectTarget {
    pub session: String,
    pub agent: Option<String>,
    pub cwd: Option<String>,
}

/// 插话 composer 的窗口 label：每 session 全局唯一。session_id 可能含 label 非法字符，
/// 用哈希编码（仅进程内聚焦去重用，无需跨进程/跨版本稳定）。
pub fn interject_label(session_id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    session_id.hash(&mut h);
    format!("interject-{:016x}", h.finish())
}

pub use platform_impl::{
    bind, host_open, host_open_as_left, host_open_history, spawn_detached, spawn_detached_from,
};
pub use platform_impl::{
    close_settings_if_running, open_target, open_test_popup, query_tray_rect_if_running,
    reload_config_if_running, shutdown_if_running,
};

mod platform_impl {
    use super::{HistoryOpenTarget, HostMsg, InterjectTarget, TrayIconRect, WindowKind};
    use crate::ipc::{self, transport};
    use std::io::{Error, ErrorKind};
    use std::time::{Duration, Instant};
    use tokio::io::BufReader;

    /// Bind the GUI Host's private local endpoint.
    pub fn bind() -> std::io::Result<transport::Listener> {
        transport::bind_role("gui-host")
    }

    /// Connect to the GUI Host's private local endpoint.
    async fn connect() -> std::io::Result<transport::Stream> {
        let stream = transport::connect_role("gui-host").await?;
        if let Some(expected) = crate::development::routing::fixture().map_err(Error::other)? {
            let (reader, mut writer) = stream.into_split();
            ipc::write_msg(&mut writer, &HostMsg::Ping).await?;
            let mut reader = BufReader::new(reader);
            let reply = tokio::time::timeout(
                Duration::from_secs(3),
                ipc::read_msg::<_, serde_json::Value>(&mut reader),
            )
            .await
            .map_err(|_| Error::new(ErrorKind::TimedOut, "GUI fixture probe timed out"))??;
            let expected = serde_json::to_value(expected).map_err(Error::other)?;
            if reply.as_ref().and_then(|reply| reply.get("systemFixture")) != Some(&expected) {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "GUI Host System fixture identity is missing or does not match",
                ));
            }
            return transport::connect_role("gui-host").await;
        }
        Ok(stream)
    }

    /// Ask an existing GUI Host to exit without starting one when none is running.
    pub async fn shutdown_if_running() -> bool {
        send_if_running(&HostMsg::Shutdown).await
    }

    /// Ask an existing GUI Host to reload `config.json` immediately without spawning one.
    pub async fn reload_config_if_running() -> bool {
        send_if_running(&HostMsg::ReloadConfig).await
    }

    /// Ask an existing GUI Host to close its standalone Settings window without spawning one.
    pub async fn close_settings_if_running() -> bool {
        send_if_running(&HostMsg::CloseSettings).await
    }

    /// Ask an existing GUI Host for the live status bar icon rect without spawning one.
    pub async fn query_tray_rect_if_running() -> Option<TrayIconRect> {
        let stream = connect().await.ok()?;
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        ipc::write_msg(&mut writer, &HostMsg::QueryTrayRect)
            .await
            .ok()?;
        match tokio::time::timeout(
            Duration::from_millis(120),
            ipc::read_msg::<_, HostMsg>(&mut reader),
        )
        .await
        {
            Ok(Ok(Some(HostMsg::TrayRect { rect }))) => rect,
            _ => None,
        }
    }

    async fn send_if_running(msg: &HostMsg) -> bool {
        let Ok(stream) = connect().await else {
            return false;
        };
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        if ipc::write_msg(&mut writer, msg).await.is_err() {
            return false;
        }
        // New Hosts acknowledge before acting. Old Hosts close the stream without an
        // acknowledgement; keep the send backward-compatible and bound the wait either way.
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            ipc::read_msg::<_, HostMsg>(&mut reader),
        )
        .await;
        true
    }

    /// Ask GUI Host (starting it if needed) to launch a Settings test popup.
    pub async fn open_test_popup() -> std::io::Result<()> {
        let stream = connect_or_start().await?;
        let (reader, mut writer) = stream.into_split();
        ipc::write_msg(&mut writer, &HostMsg::OpenTestPopup).await?;
        let mut reader = BufReader::new(reader);
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            ipc::read_msg::<_, HostMsg>(&mut reader),
        )
        .await;
        Ok(())
    }

    /// 后台拉起宿主进程（`AskHuman --gui-host`，detach 新会话脱离调用方终端）。
    /// 单实例由宿主自身的跨进程文件锁去重——重复 spawn 的多余进程会因抢锁失败而立即退出。
    pub fn spawn_detached() -> std::io::Result<()> {
        let exe = crate::executable::launch_path()?;
        spawn_detached_from(&exe)
    }

    /// Start GUI Host from a caller-supplied stable disk path.
    ///
    /// The running executable can be replaced during self-update. In particular, Linux may then
    /// report `current_exe()` as a deleted inode path, so the old Host passes its launch path here.
    pub fn spawn_detached_from(exe: &std::path::Path) -> std::io::Result<()> {
        crate::development::routing::guard_fixture_program(exe.as_os_str())?;
        use std::process::{Command, Stdio};

        let mut cmd = Command::new(exe);
        if let Some(home) = crate::development::routing::background_account_home() {
            cmd.env("HOME", home);
        }
        crate::development::clear_client_context(&mut cmd);
        crate::executable::set_launch_entry(&mut cmd, exe);
        cmd.arg("--gui-host")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        crate::daemon::spawn::configure_background(&mut cmd);
        crate::daemon::spawn::spawn_and_reap(&mut cmd).map(|_| ())
    }

    /// 把「打开窗口」请求路由到宿主（spec D3）。同步阻塞，内部在独立线程跑一个 current-thread
    /// 运行时，避免在 Tauri 命令（可能已处于某 tokio 运行时上下文）中嵌套运行时而 panic。
    ///
    /// 流程：连宿主 → 发 `OpenWindow` → 返回；连不上则 `spawn --gui-host` 后轮询重连。
    /// 全程失败返回 `Err`，调用方据此回退到「本进程直接建窗」兜底（保证至少能打开窗口）。
    /// `target.session` 也用于 Agent 窗口预选；`target.agent/cwd` 仅插话窗口使用；
    /// `todo` preselects a todo in Todos or NewTask.
    pub fn host_open(
        kind: WindowKind,
        all: bool,
        project: Option<String>,
        target: Option<InterjectTarget>,
        todo: Option<String>,
    ) -> std::io::Result<()> {
        host_open_inner(kind, all, project, target, todo, None, false)
    }

    /// Open the History or Todos window from a neutral entry: a fresh window starts on its
    /// default overview (History: all projects and sessions; Todos: All todos), and one that is
    /// already open is only brought forward without changing its current scope.
    pub fn host_open_as_left(kind: WindowKind) -> std::io::Result<()> {
        host_open_inner(
            kind,
            matches!(kind, WindowKind::History),
            None,
            None,
            None,
            None,
            true,
        )
    }

    /// Open or retarget the global history window from a popup's exact caller binding.
    pub fn host_open_history(
        project: Option<String>,
        history_target: Option<HistoryOpenTarget>,
    ) -> std::io::Result<()> {
        host_open_inner(
            WindowKind::History,
            false,
            project,
            None,
            None,
            history_target,
            false,
        )
    }

    fn host_open_inner(
        kind: WindowKind,
        all: bool,
        project: Option<String>,
        target: Option<InterjectTarget>,
        todo: Option<String>,
        history_target: Option<HistoryOpenTarget>,
        keep: bool,
    ) -> std::io::Result<()> {
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(host_open_async(
                kind,
                all,
                project,
                target,
                todo,
                history_target,
                keep,
            ))
        });
        match handle.join() {
            Ok(r) => r,
            Err(_) => Err(Error::other("host_open worker panicked")),
        }
    }

    async fn host_open_async(
        kind: WindowKind,
        all: bool,
        project: Option<String>,
        target: Option<InterjectTarget>,
        todo: Option<String>,
        history_target: Option<HistoryOpenTarget>,
        keep: bool,
    ) -> std::io::Result<()> {
        let stream = connect_or_start().await?;
        send_open(
            stream,
            kind,
            all,
            project,
            target,
            todo,
            history_target,
            keep,
        )
        .await
    }

    async fn connect_or_start() -> std::io::Result<transport::Stream> {
        if let Ok(stream) = connect().await {
            return Ok(stream);
        }
        spawn_detached()?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) {
            tokio::time::sleep(Duration::from_millis(80)).await;
            if let Ok(stream) = connect().await {
                return Ok(stream);
            }
        }
        Err(Error::new(
            ErrorKind::TimedOut,
            "gui-host did not become ready in time",
        ))
    }

    pub async fn open_target(target: super::TargetWindow) -> std::io::Result<()> {
        let stream = connect_or_start().await?;
        let (r, mut w) = stream.into_split();
        ipc::write_msg(&mut w, &HostMsg::OpenWindowV7(target)).await?;
        match tokio::time::timeout(
            Duration::from_secs(5),
            ipc::read_msg::<_, HostMsg>(&mut BufReader::new(r)),
        )
        .await
        {
            Ok(Ok(Some(HostMsg::OpenWindowAcceptedV7 {
                protocol_version: ipc::PROTOCOL_VERSION,
            }))) => Ok(()),
            Ok(Ok(Some(HostMsg::OpenWindowRejectedV7 { reason }))) => Err(Error::other(reason)),
            _ => Err(Error::other("GUI host did not accept the targeted window")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_open(
        stream: transport::Stream,
        kind: WindowKind,
        all: bool,
        project: Option<String>,
        target: Option<InterjectTarget>,
        todo: Option<String>,
        history_target: Option<HistoryOpenTarget>,
        keep: bool,
    ) -> std::io::Result<()> {
        let (r, mut w) = stream.into_split();
        let (session, agent, cwd) = match target {
            Some(t) => (Some(t.session), t.agent, t.cwd),
            None => (None, None, None),
        };
        // 写出请求并 flush；内核缓冲该行，即便随后关闭连接，宿主仍能读到。
        ipc::write_msg(
            &mut w,
            &HostMsg::OpenWindow {
                kind,
                all,
                project,
                session,
                agent,
                cwd,
                todo,
                history_target,
                keep,
            },
        )
        .await?;
        // 读一行作为「已受理」回执（宿主收到后回 Ping 作为 ack）；超时也按成功处理（已写入内核缓冲）。
        let mut reader = BufReader::new(r);
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            ipc::read_msg::<_, HostMsg>(&mut reader),
        )
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_ping_metadata_remains_readable_by_the_old_unit_variant() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "camelCase")]
        enum OldHostMsg {
            Ping,
        }
        let json =
            r#"{"type":"ping","systemFixture":{"version":2,"accountHome":"/tmp/private-user"}}"#;
        assert!(matches!(
            serde_json::from_str::<OldHostMsg>(json).unwrap(),
            OldHostMsg::Ping
        ));
        assert!(matches!(
            serde_json::from_str::<HostMsg>(json).unwrap(),
            HostMsg::Ping
        ));
    }

    #[cfg(unix)]
    #[test]
    fn explicit_gui_launch_hands_off_the_selected_entry() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("gui host");
        let capture = directory.path().join("gui host.capture");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" \"${ASKHUMAN_INTERNAL_LAUNCH_ENTRY-}\" > \"$0.capture\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        spawn_detached_from(&executable).unwrap();
        #[cfg(target_os = "linux")]
        let expected = format!("--gui-host\n{}\n", executable.display());
        #[cfg(not(target_os = "linux"))]
        let expected = "--gui-host\n\n".to_owned();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if std::fs::read_to_string(&capture).ok().as_deref() == Some(expected.as_str()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "GUI launch did not capture the expected entry"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn history_target_roundtrips_and_old_open_window_defaults_none() {
        let target = HistoryOpenTarget::Agent {
            agent_kind: "codex".into(),
            session_id: "session-1".into(),
            from_ms: None,
            to_ms: None,
        };
        let json = serde_json::to_string(&target).unwrap();
        assert!(json.contains(r#""type":"agent""#));
        assert!(json.contains(r#""agentKind":"codex""#));
        // A target without a stretch stays the shape older windows already read.
        assert!(!json.contains("fromMs") && !json.contains("toMs"));
        assert_eq!(
            serde_json::from_str::<HistoryOpenTarget>(&json).unwrap(),
            target
        );

        let stretch = HistoryOpenTarget::Agent {
            agent_kind: "codex".into(),
            session_id: "session-1".into(),
            from_ms: Some(1_000),
            to_ms: Some(2_000),
        };
        let json = serde_json::to_string(&stretch).unwrap();
        assert!(json.contains(r#""fromMs":1000"#) && json.contains(r#""toMs":2000"#));
        assert_eq!(
            serde_json::from_str::<HistoryOpenTarget>(&json).unwrap(),
            stretch
        );

        let channel = HistoryOpenTarget::Channel {
            channel: "away".into(),
        };
        let json = serde_json::to_string(&channel).unwrap();
        assert_eq!(json, r#"{"type":"channel","channel":"away"}"#);
        assert_eq!(
            serde_json::from_str::<HistoryOpenTarget>(&json).unwrap(),
            channel
        );

        let legacy = r#"{"type":"openWindow","kind":"history","all":false}"#;
        assert!(matches!(
            serde_json::from_str::<HostMsg>(legacy).unwrap(),
            HostMsg::OpenWindow {
                history_target: None,
                ..
            }
        ));
    }

    #[test]
    fn keep_travels_only_when_set_and_an_older_message_means_not_kept() {
        let kept = HostMsg::OpenWindow {
            kind: WindowKind::History,
            all: false,
            project: None,
            session: None,
            agent: None,
            cwd: None,
            todo: None,
            history_target: None,
            keep: true,
        };
        let json = serde_json::to_string(&kept).unwrap();
        assert!(json.contains(r#""keep":true"#));
        assert!(matches!(
            serde_json::from_str::<HostMsg>(&json).unwrap(),
            HostMsg::OpenWindow { keep: true, .. }
        ));

        // A request that is not kept keeps the shape an older host already reads.
        let plain = HostMsg::OpenWindow {
            kind: WindowKind::Todos,
            all: false,
            project: None,
            session: None,
            agent: None,
            cwd: None,
            todo: None,
            history_target: None,
            keep: false,
        };
        assert!(!serde_json::to_string(&plain).unwrap().contains("keep"));
        let legacy = r#"{"type":"openWindow","kind":"todos"}"#;
        assert!(matches!(
            serde_json::from_str::<HostMsg>(legacy).unwrap(),
            HostMsg::OpenWindow { keep: false, .. }
        ));
    }

    #[test]
    fn the_setup_window_kind_travels_as_lowercase_setup_with_its_page() {
        assert_eq!(
            serde_json::to_string(&WindowKind::Setup).unwrap(),
            r#""setup""#
        );
        let msg = r#"{"type":"openWindow","kind":"setup","project":"remote"}"#;
        match serde_json::from_str::<HostMsg>(msg).unwrap() {
            HostMsg::OpenWindow { kind, project, .. } => {
                assert_eq!(kind, WindowKind::Setup);
                assert_eq!(project.as_deref(), Some("remote"));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn tray_rect_messages_roundtrip_and_omit_none() {
        let query = serde_json::to_string(&HostMsg::QueryTrayRect).unwrap();
        assert_eq!(query, r#"{"type":"queryTrayRect"}"#);
        assert!(matches!(
            serde_json::from_str::<HostMsg>(&query).unwrap(),
            HostMsg::QueryTrayRect
        ));

        let empty = serde_json::to_string(&HostMsg::TrayRect { rect: None }).unwrap();
        assert_eq!(empty, r#"{"type":"trayRect"}"#);
        assert!(matches!(
            serde_json::from_str::<HostMsg>(&empty).unwrap(),
            HostMsg::TrayRect { rect: None }
        ));

        let rect = TrayIconRect {
            x: 2450.5,
            y: 0.0,
            width: 28.0,
            height: 24.0,
            screen_x: 0.0,
            screen_y: 0.0,
            screen_width: 3008.0,
            screen_height: 1692.0,
        };
        let populated = serde_json::to_string(&HostMsg::TrayRect { rect: Some(rect) }).unwrap();
        match serde_json::from_str::<HostMsg>(&populated).unwrap() {
            HostMsg::TrayRect { rect: Some(got) } => assert_eq!(got, rect),
            other => panic!("unexpected message: {other:?}"),
        }
    }
}
