//! Whether the Popup Host is the active application, for the "peek" rule of the shared popup page: an expanded
//! window that shows only requests put aside shrinks back to the small window when the user leaves AskHuman
//! (docs/specs/popup-inbox-collapse.md C23, docs/plans/popup-inbox-collapse.md 2.5).
//!
//! macOS reports the application's activation (NSApplication notifications). Unlike a window's key state it is not
//! disturbed by the sheets, file panels and Quick Look panel of this process. Elsewhere the popup window's focus
//! stands in for it; the page's short grace period absorbs focus moving between windows of the process.

use tauri::{AppHandle, WebviewWindow};

/// Event carrying a `bool`: the process became (`true`) or stopped being (`false`) the active application.
const EVENT: &str = "popup-app-active";

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    use tauri::{AppHandle, Emitter, Manager};

    static APP: OnceLock<AppHandle> = OnceLock::new();
    static APP_ACTIVE: AtomicBool = AtomicBool::new(false);
    static RESTORED: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>> =
        std::sync::Mutex::new(None);

    unsafe extern "C" {
        fn ah_mini_hover(window: *mut std::ffi::c_void, changed: extern "C" fn(bool));
        fn ah_peek_hover(
            window: *mut std::ffi::c_void,
            slot: i32,
            changed: extern "C" fn(i32, bool),
        );
        fn ah_popup_activation_observe(
            window: *mut std::ffi::c_void,
            changed: extern "C" fn(i32),
            minimized: extern "C" fn(i32),
            screens_changed: extern "C" fn(),
            space_changed: extern "C" fn(),
            activated: extern "C" fn(i32),
        ) -> i32;
    }

    pub fn is_app_active() -> bool {
        APP_ACTIVE.load(Ordering::SeqCst)
    }

    extern "C" fn changed(active: i32) {
        let is_active = active != 0;
        APP_ACTIVE.store(is_active, Ordering::SeqCst);
        if let Some(app) = APP.get() {
            if is_active
                && app
                    .try_state::<crate::app::popup_inbox::Inbox>()
                    .is_some_and(|i| i.persistent())
            {
                crate::app::inbox_window::dismiss_peeks(app);
                if let Some(main) = app.get_webview_window("popup") {
                    if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false) {
                        crate::app::macos_notify::clear_all(app);
                    }
                }
            }
            let _ = app.emit(super::EVENT, is_active);
        }
    }

    extern "C" fn space_changed() {
        if let Some(app) = APP.get() {
            crate::app::inbox_window::dismiss_peeks(app);
        }
    }

    extern "C" fn screens_changed() {
        if let Some(app) = APP.get() {
            let _ = app.emit("popup-displays-changed", ());
        }
    }

    extern "C" fn minimized(value: i32) {
        if value == 0 {
            if let Some(sender) = RESTORED.lock().unwrap().take() {
                let _ = sender.send(());
            }
        }
        if let Some(app) = APP.get() {
            if value != 0 {
                crate::app::inbox_window::dismiss_peeks(app);
            }
            if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
                inbox.set_inbox_visible(value == 0);
            }
            let _ = app.emit("popup-inbox-minimized", value != 0);
        }
    }

    // The Dock restores the old stacking order at the end of its animation. Raise only
    // after didDeminiaturize, while the inbox transition lock serializes restorations.
    pub async fn restore_minimized(window: &tauri::WebviewWindow) -> Result<(), String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |platform| {
                // SAFETY: the WebView's NSWindow belongs to this main-thread callback.
                let native = unsafe { &*platform.ns_window().cast::<objc2_app_kit::NSWindow>() };
                if native.isMiniaturized() {
                    *RESTORED.lock().unwrap() = Some(tx);
                    native.deminiaturize(None);
                } else {
                    let _ = tx.send(());
                }
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())
    }

    extern "C" fn mini_pointer(inside: bool) {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(
                crate::app::inbox_window::LABEL,
                "popup-mini-pointer",
                inside,
            );
        }
    }

    extern "C" fn peek_pointer(slot: i32, inside: bool) {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(
                crate::app::inbox_peek::label(slot as usize).as_str(),
                "popup-peek-pointer",
                inside,
            );
        }
    }

    pub fn observe_peek(window: &tauri::WebviewWindow, slot: usize) {
        let _ = APP.set(window.app_handle().clone());
        if let Ok(ptr) = window.ns_window() {
            // SAFETY: registered on the main thread with the slot's live NSWindow.
            unsafe { ah_peek_hover(ptr, slot as i32, peek_pointer) };
        }
    }

    pub fn observe_mini(window: &tauri::WebviewWindow) {
        let _ = APP.set(window.app_handle().clone());
        if let Ok(ptr) = window.ns_window() {
            // SAFETY: registered once when creating the mini on the main thread.
            unsafe { ah_mini_hover(ptr, mini_pointer) };
        }
    }

    pub fn observe(window: &tauri::WebviewWindow) -> tauri::Result<bool> {
        let _ = APP.set(window.app_handle().clone());
        // SAFETY: called on the main thread with the live popup's NSWindow.
        let active = unsafe {
            ah_popup_activation_observe(
                window.ns_window()?,
                changed,
                minimized,
                screens_changed,
                space_changed,
                crate::app::inbox_zorder::record_activated_pid,
            ) != 0
        };
        APP_ACTIVE.store(active, Ordering::SeqCst);
        Ok(active)
    }
}

#[cfg(target_os = "macos")]
pub(super) use platform::{is_app_active, observe_mini, observe_peek, restore_minimized};

/// Starts reporting changes (idempotent) and returns whether this process is the active application right now.
/// The page asks once after it listens; later changes arrive as `popup-app-active` events.
pub async fn start(app: &AppHandle, window: &WebviewWindow) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let window = window.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(platform::observe(&window));
        })
        .map_err(|e| e.to_string())?;
        rx.await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        window_is_focused(window)
    }
}

/// Windows and Linux: whether the popup window has the focus right now (the start state of the page's rule).
/// Like `window_focus`, this is not gated by `cfg`, so a macOS build type-checks it too.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn window_is_focused(window: &WebviewWindow) -> Result<bool, String> {
    window.is_focused().map_err(|e| e.to_string())
}

/// Windows and Linux: the popup window gaining or losing the focus is the activation signal.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn window_focus(app: &AppHandle, focused: bool) {
    use tauri::Emitter;
    let _ = app.emit(EVENT, focused);
}
