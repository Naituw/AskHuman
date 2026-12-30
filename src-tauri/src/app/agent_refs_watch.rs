//! Event-driven watcher for inline `agent-ref` chip state/title updates (`docs/specs/agent-refs.md`).
//!
//! Watches `config_dir()/agents.json` and `state_dir()/session-titles.json` using OS file-system
//! notifications (zero polling) and emits `"agent-refs-updated"` to windows in this process so
//! Popup and History windows refresh live session chips immediately on lifecycle or title changes.

use std::time::Duration;
use tauri::{AppHandle, Emitter};

const COALESCE_MS: Duration = Duration::from_millis(150);

/// Notify every window in this process whenever `agents.json` or `session-titles.json` changes.
pub(super) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut agents_rx = crate::daemon::config_watch::spawn_file(
            crate::paths::config_dir(),
            crate::paths::AGENTS_FILE_NAME,
        );
        let mut titles_rx = crate::daemon::config_watch::spawn_file(
            crate::paths::state_dir(),
            crate::paths::SESSION_TITLES_FILE_NAME,
        );
        loop {
            let received = tokio::select! {
                ev = agents_rx.recv() => ev.is_some(),
                ev = titles_rx.recv() => ev.is_some(),
            };
            if !received {
                break;
            }
            // Coalesce burst writes (e.g. a rename updating both stores) into one frontend refresh.
            let deadline = tokio::time::Instant::now() + COALESCE_MS;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    ev = agents_rx.recv() => if ev.is_none() { break; },
                    ev = titles_rx.recv() => if ev.is_none() { break; },
                }
            }
            if app.emit("agent-refs-updated", ()).is_err() {
                break;
            }
        }
    });
}
