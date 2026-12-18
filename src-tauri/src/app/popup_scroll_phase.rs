//! Native macOS `NSEvent` scroll-wheel phase bridge for popup windows.
//!
//! Forwards hardware trackpad contact/lift (`phase`) and inertia (`momentumPhase`) metadata to the
//! popup WebView (`window.__ahNativeScrollWheel`) so pull-at-top session history reveals react at
//! 0ms on finger release and ignore trackpad inertia without blocking native scrolling.

use tauri::WebviewWindow;

/// Registers the popup window's `WKWebView` with the read-only AppKit scroll-wheel phase monitor.
/// Non-macOS platforms rely on the frontend's DOM `wheel` fallback.
pub fn install<R: tauri::Runtime>(window: &WebviewWindow<R>) {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn ah_popup_scroll_phase_install(
                ns_window: *mut std::ffi::c_void,
                web_view: *mut std::ffi::c_void,
            ) -> i32;
        }
        let _ = window.with_webview(|platform| {
            // SAFETY: `with_webview` runs on the main thread with live `NSWindow` and `WKWebView` pointers.
            let _ =
                unsafe { ah_popup_scroll_phase_install(platform.ns_window(), platform.inner()) };
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}
