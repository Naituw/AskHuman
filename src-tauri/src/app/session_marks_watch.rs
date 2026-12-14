//! Session marks are written by the daemon, in another process, into `session-marks.json`. Every
//! window that draws a mark reads the file again when it changes (`docs/specs/session-marks.md`).

use tauri::{AppHandle, Emitter};

/// Tell the windows of this process, each time the marks file really changes, to read it again.
pub(super) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut changes = crate::daemon::config_watch::spawn_file(
            crate::paths::state_dir(),
            crate::paths::SESSION_MARKS_FILE_NAME,
        );
        while changes.recv().await.is_some() {
            // The app is gone: nothing is left to tell.
            if app.emit("session-marks-updated", ()).is_err() {
                break;
            }
        }
    });
}
