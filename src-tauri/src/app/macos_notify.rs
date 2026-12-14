//! Native macOS local notifications for persistent inbox mode, routed through the signed
//! `AskHuman Inbox.app` bundle (`UNUserNotificationCenter`).
use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::collections::HashSet;
use tauri::AppHandle;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPayload {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationStatus {
    pub supported: bool,
    pub status: String,
}

/// Decide whether a new arrival in persistent workspace mode should post a macOS notification.
pub(crate) fn should_post_notification(
    enabled: bool,
    is_quiet: bool,
    main_foreground: bool,
    mini_handles_arrival: bool,
) -> bool {
    enabled && !is_quiet && !main_foreground && !mini_handles_arrival
}

/// Use macOS system notification sound only when AskHuman's own popup sound is unset/disabled.
pub(crate) fn should_use_system_sound(popup_sound: &str) -> bool {
    popup_sound.trim().is_empty()
}

/// Format a compact inbox row into native notification title, subtitle, body, and thread key.
#[allow(clippy::too_many_arguments)] // the arguments mirror the fields of one inbox row
pub(crate) fn build_payload(
    id: &str,
    row_title: &str,
    row_body: &str,
    row_question: &str,
    row_agent: &str,
    row_session: Option<&str>,
    row_project: Option<&str>,
    row_host: Option<&str>,
) -> NotificationPayload {
    let title = [row_title, row_project.unwrap_or("")]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("AskHuman")
        .to_owned();

    let mut subtitle_parts: Vec<&str> = Vec::new();
    if let Some(host) = row_host.map(str::trim).filter(|s| !s.is_empty()) {
        subtitle_parts.push(host);
    }
    if let Some(project) = row_project
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != title)
    {
        subtitle_parts.push(project);
    }
    let agent = row_agent.trim();
    if !agent.is_empty() && agent != title {
        subtitle_parts.push(agent);
    }
    let subtitle = subtitle_parts.join(" · ");

    let body = [row_question, row_body, row_title]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();

    let thread_id = [
        row_session.unwrap_or(""),
        row_project.unwrap_or(""),
        row_host.unwrap_or(""),
        id,
    ]
    .into_iter()
    .map(str::trim)
    .find(|s| !s.is_empty())
    .unwrap_or(id)
    .to_owned();

    NotificationPayload {
        id: id.to_owned(),
        title,
        subtitle,
        body,
        thread_id,
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex as StdMutex};
    use tauri::{Emitter, Manager};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::{Child, ChildStdin, Command};
    use tokio::sync::{oneshot, Mutex};

    type PendingReplies = Arc<StdMutex<HashMap<u64, oneshot::Sender<HelperReply>>>>;

    #[derive(Debug, Clone, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct HelperEvent {
        event: String,
        #[serde(default)]
        req_id: Option<u64>,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        granted: Option<bool>,
    }

    #[derive(Debug, Clone)]
    struct HelperReply {
        status: String,
        #[allow(dead_code)]
        granted: Option<bool>,
    }

    struct LiveHelper {
        _child: Child,
        stdin: ChildStdin,
    }

    struct ServiceInner {
        helper: Option<LiveHelper>,
        next_req_id: u64,
        pending: PendingReplies,
    }

    pub struct MacNotifier {
        service: Arc<Mutex<ServiceInner>>,
        notified_ids: StdMutex<HashSet<String>>,
    }

    impl Default for MacNotifier {
        fn default() -> Self {
            Self {
                service: Arc::new(Mutex::new(ServiceInner {
                    helper: None,
                    next_req_id: 1,
                    pending: Arc::new(StdMutex::new(HashMap::new())),
                })),
                notified_ids: StdMutex::new(HashSet::new()),
            }
        }
    }

    impl MacNotifier {
        pub fn new() -> Self {
            Self::default()
        }

        async fn ensure_helper(&self, app: &AppHandle) -> Result<(), String> {
            let mut guard = self.service.lock().await;
            if guard.helper.is_some() {
                return Ok(());
            }
            let exe = tokio::task::spawn_blocking(
                crate::integrations::inbox_launcher::ensure_helper_ready,
            )
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            let mut child = Command::new(&exe)
                .arg("--notify-service")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("failed to launch AskHuman Inbox helper: {e}"))?;

            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| "helper stdin unavailable".to_owned())?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| "helper stdout unavailable".to_owned())?;

            let pending = Arc::clone(&guard.pending);
            let service_ref = Arc::clone(&self.service);
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(ev) = serde_json::from_str::<HelperEvent>(&line) else {
                        continue;
                    };
                    match ev.event.as_str() {
                        "reply" => {
                            if let Some(req_id) = ev.req_id {
                                if let Some(tx) = pending.lock().unwrap().remove(&req_id) {
                                    let _ = tx.send(HelperReply {
                                        status: ev.status.unwrap_or_else(|| "unknown".to_owned()),
                                        granted: ev.granted,
                                    });
                                }
                            }
                        }
                        "statusChanged" => {
                            if let Some(status) = ev.status {
                                let _ = app_handle.emit("inbox-notification-status", status);
                            }
                        }
                        "clicked" => {
                            let id = ev.id.unwrap_or_default();
                            handle_clicked(&app_handle, id);
                        }
                        "reopen" => {
                            handle_reopen(&app_handle);
                        }
                        _ => {}
                    }
                }
                // Clear dead helper handle and wake any pending waiters.
                {
                    let mut inner = service_ref.lock().await;
                    inner.helper = None;
                }
                pending.lock().unwrap().clear();
            });

            guard.helper = Some(LiveHelper {
                _child: child,
                stdin,
            });
            Ok(())
        }

        async fn send_line(&self, app: &AppHandle, line: &str) -> Result<(), String> {
            self.ensure_helper(app).await?;
            let mut guard = self.service.lock().await;
            let Some(helper) = guard.helper.as_mut() else {
                return Err("helper not running".to_owned());
            };
            if let Err(err) = helper.stdin.write_all(line.as_bytes()).await {
                guard.helper = None;
                return Err(err.to_string());
            }
            if let Err(err) = helper.stdin.flush().await {
                guard.helper = None;
                return Err(err.to_string());
            }
            Ok(())
        }

        async fn send_if_running(&self, line: &str) {
            let mut guard = self.service.lock().await;
            let Some(helper) = guard.helper.as_mut() else {
                return;
            };
            if helper.stdin.write_all(line.as_bytes()).await.is_err()
                || helper.stdin.flush().await.is_err()
            {
                guard.helper = None;
            }
        }

        async fn request_reply(
            &self,
            app: &AppHandle,
            op: &str,
            timeout: std::time::Duration,
        ) -> Result<HelperReply, String> {
            self.ensure_helper(app).await?;
            let (req_id, rx, line) = {
                let mut guard = self.service.lock().await;
                let req_id = guard.next_req_id;
                guard.next_req_id = guard.next_req_id.wrapping_add(1);
                let (tx, rx) = oneshot::channel();
                guard.pending.lock().unwrap().insert(req_id, tx);
                let line = format!("{}\n", serde_json::json!({ "op": op, "reqId": req_id }));
                (req_id, rx, line)
            };
            if let Err(err) = self.send_line(app, &line).await {
                let guard = self.service.lock().await;
                guard.pending.lock().unwrap().remove(&req_id);
                return Err(err);
            }
            match tokio::time::timeout(timeout, rx).await {
                Ok(Ok(reply)) => Ok(reply),
                _ => {
                    let guard = self.service.lock().await;
                    guard.pending.lock().unwrap().remove(&req_id);
                    Err("timed out waiting for AskHuman Inbox notification helper".to_owned())
                }
            }
        }
    }

    fn handle_clicked(app: &AppHandle, id: String) {
        if let Some(notifier) = app.try_state::<MacNotifier>() {
            notifier.notified_ids.lock().unwrap().clear();
        }
        if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
            if inbox.persistent() {
                let target = if !id.is_empty() && inbox.request(&id).is_ok() {
                    id
                } else {
                    String::new()
                };
                inbox.request_focus(app, target);
            }
        }
    }

    fn handle_reopen(app: &AppHandle) {
        if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
            if inbox.persistent() {
                inbox.request_focus(app, String::new());
            }
        }
    }

    pub fn warmup(app: &AppHandle, persistent: bool) {
        if !persistent || crate::development::routing::keychain_withheld() {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = tokio::task::spawn_blocking(|| crate::integrations::inbox_launcher::sync(true))
                .await;
            if crate::config::AppConfig::load_without_secrets()
                .experimental
                .inbox_system_notifications
            {
                if let Some(notifier) = app.try_state::<MacNotifier>() {
                    let _ = notifier.ensure_helper(&app).await;
                }
            }
        });
    }

    pub fn post(app: &AppHandle, payload: NotificationPayload, play_system_sound: bool) {
        if crate::development::routing::keychain_withheld() {
            return;
        }
        let Some(notifier) = app.try_state::<MacNotifier>() else {
            return;
        };
        notifier
            .notified_ids
            .lock()
            .unwrap()
            .insert(payload.id.clone());
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(notifier) = app.try_state::<MacNotifier>() else {
                return;
            };
            let line = format!(
                "{}\n",
                serde_json::json!({
                    "op": "post",
                    "id": payload.id,
                    "title": payload.title,
                    "subtitle": payload.subtitle,
                    "body": payload.body,
                    "threadId": payload.thread_id,
                    "sound": play_system_sound,
                })
            );
            let _ = notifier.send_line(&app, &line).await;
        });
    }

    pub fn retain_pending(app: &AppHandle, live_ids: &HashSet<String>) {
        let Some(notifier) = app.try_state::<MacNotifier>() else {
            return;
        };
        let removed: Vec<String> = {
            let mut tracked = notifier.notified_ids.lock().unwrap();
            let gone: Vec<String> = tracked
                .iter()
                .filter(|id| !live_ids.contains(*id))
                .cloned()
                .collect();
            for id in &gone {
                tracked.remove(id);
            }
            gone
        };
        if removed.is_empty() {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(notifier) = app.try_state::<MacNotifier>() else {
                return;
            };
            let line = format!(
                "{}\n",
                serde_json::json!({ "op": "remove", "ids": removed })
            );
            notifier.send_if_running(&line).await;
        });
    }

    pub fn clear_all(app: &AppHandle) {
        let Some(notifier) = app.try_state::<MacNotifier>() else {
            return;
        };
        notifier.notified_ids.lock().unwrap().clear();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(notifier) = app.try_state::<MacNotifier>() else {
                return;
            };
            notifier.send_if_running("{\"op\":\"clearAll\"}\n").await;
        });
    }

    async fn oneshot_helper(arg: &str, timeout: std::time::Duration) -> Result<String, String> {
        let exe =
            tokio::task::spawn_blocking(crate::integrations::inbox_launcher::ensure_helper_ready)
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
        let out = tokio::time::timeout(
            timeout,
            Command::new(&exe)
                .arg(arg)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| "timed out querying notification settings".to_owned())?
        .map_err(|e| e.to_string())?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
                if let Some(status) = val.get("status").and_then(|v| v.as_str()) {
                    return Ok(status.to_owned());
                }
            }
        }
        Ok("unknown".to_owned())
    }

    pub async fn status(app: &AppHandle) -> Result<NotificationStatus, String> {
        if crate::development::routing::keychain_withheld() {
            return Ok(NotificationStatus {
                supported: true,
                status: "notDetermined".to_owned(),
            });
        }
        let timeout = std::time::Duration::from_secs(5);
        let status = if let Some(notifier) = app.try_state::<MacNotifier>() {
            notifier.request_reply(app, "status", timeout).await?.status
        } else {
            oneshot_helper("--status", timeout).await?
        };
        Ok(NotificationStatus {
            supported: true,
            status,
        })
    }

    pub async fn request_permission(app: &AppHandle) -> Result<NotificationStatus, String> {
        if crate::development::routing::keychain_withheld() {
            return Ok(NotificationStatus {
                supported: true,
                status: "notDetermined".to_owned(),
            });
        }
        // Give the user ample time to respond to macOS's permission banner without killing the helper.
        let timeout = std::time::Duration::from_secs(120);
        let status = if let Some(notifier) = app.try_state::<MacNotifier>() {
            notifier
                .request_reply(app, "requestAuth", timeout)
                .await?
                .status
        } else {
            oneshot_helper("--request-auth", timeout).await?
        };
        let _ = app.emit("inbox-notification-status", status.clone());
        Ok(NotificationStatus {
            supported: true,
            status,
        })
    }

    pub fn open_settings() -> Result<(), String> {
        let url = format!(
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={}",
            crate::integrations::inbox_launcher::bundle_id()
        );
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MacNotifier;

    impl MacNotifier {
        pub fn new() -> Self {
            Self
        }
    }

    pub fn warmup(_app: &AppHandle, _persistent: bool) {}
    pub fn clear_all(_app: &AppHandle) {}

    pub async fn status(_app: &AppHandle) -> Result<NotificationStatus, String> {
        Ok(NotificationStatus {
            supported: false,
            status: "unsupported".to_owned(),
        })
    }

    pub async fn request_permission(_app: &AppHandle) -> Result<NotificationStatus, String> {
        Ok(NotificationStatus {
            supported: false,
            status: "unsupported".to_owned(),
        })
    }

    pub fn open_settings() -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{clear_all, warmup, MacNotifier};
// Only the macOS inbox code posts or retains notifications.
#[cfg(target_os = "macos")]
pub use imp::{post, retain_pending};

#[tauri::command]
pub async fn inbox_notification_status(app: AppHandle) -> Result<NotificationStatus, String> {
    imp::status(&app).await
}

#[tauri::command]
pub async fn inbox_notification_request_permission(
    app: AppHandle,
) -> Result<NotificationStatus, String> {
    imp::request_permission(&app).await
}

#[tauri::command]
pub async fn inbox_notification_open_settings() -> Result<(), String> {
    imp::open_settings()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_when_disabled_quiet_foreground_or_mini_handles_arrival() {
        // Background main window, enabled, normal arrival -> notify.
        assert!(should_post_notification(true, false, false, false));
        // Disabled -> never notify.
        assert!(!should_post_notification(false, false, false, false));
        // Quiet note -> never notify.
        assert!(!should_post_notification(true, true, false, false));
        // Main window in foreground -> suppress.
        assert!(!should_post_notification(true, false, true, false));
        // Closed/minimized with mini window handling arrival -> do not duplicate.
        assert!(!should_post_notification(true, false, false, true));
    }

    #[test]
    fn uses_system_sound_only_when_popup_sound_is_unset() {
        assert!(should_use_system_sound(""));
        assert!(should_use_system_sound("   "));
        assert!(!should_use_system_sound("Glass"));
        assert!(!should_use_system_sound("Ping"));
    }

    #[test]
    fn builds_concise_notification_payload_with_host_project_and_agent() {
        let p = build_payload(
            "req-42",
            "Refactor auth flow",
            "Body summary",
            "Should we migrate tokens now?",
            "Claude Code",
            Some("sess-1"),
            Some("HumanInLoop"),
            Some("Mac Studio"),
        );
        assert_eq!(p.id, "req-42");
        assert_eq!(p.title, "Refactor auth flow");
        assert_eq!(p.subtitle, "Mac Studio · HumanInLoop · Claude Code");
        assert_eq!(p.body, "Should we migrate tokens now?");
        assert_eq!(p.thread_id, "sess-1");
    }

    #[test]
    fn omits_duplicate_project_from_subtitle_and_falls_back_to_body() {
        let p = build_payload(
            "req-7",
            "HumanInLoop",
            "Review the patch before merging",
            "",
            "Codex",
            None,
            Some("HumanInLoop"),
            None,
        );
        assert_eq!(p.title, "HumanInLoop");
        assert_eq!(p.subtitle, "Codex");
        assert_eq!(p.body, "Review the patch before merging");
        assert_eq!(p.thread_id, "HumanInLoop");
    }
}
