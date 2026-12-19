//! Restore the persistent inbox among windows on its own layer without taking focus.
#![cfg_attr(target_os = "linux", allow(dead_code))]

use std::collections::HashSet;
use std::sync::Mutex;
use tauri::WebviewWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowEntry {
    pub id: i64,
    pub pid: i32,
}

#[derive(Clone, Debug, Default)]
pub struct ClosedZOrder {
    pub layer: i32,
    pub was_top: bool,
    pub below: Vec<WindowEntry>,
    pub activated_pids: HashSet<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReopenPlacement {
    Top,
    Above(i64),
    Below(i64),
    Bottom,
}

/// Both stacks run front to back and omit other windows of the popup host.
pub fn plan_reopen_order(
    saved: Option<&ClosedZOrder>,
    live_stack: &[WindowEntry],
    my_pid: i32,
    frontmost_pid: i32,
) -> ReopenPlacement {
    use ReopenPlacement::*;
    let other_active = frontmost_pid != 0 && frontmost_pid != my_pid;
    let min_allowed_idx = live_stack
        .iter()
        .take_while(|w| other_active && w.pid == frontmost_pid)
        .count();
    let Some(saved) = saved else {
        return live_stack[..min_allowed_idx]
            .last()
            .map_or(Top, |w| Below(w.id));
    };
    if saved.was_top && !other_active && saved.activated_pids.is_empty() {
        return Top;
    }

    // Scan in live order: two surviving anchors may have traded places since close.
    live_stack[min_allowed_idx..]
        .iter()
        .find(|w| {
            !(other_active && w.pid == frontmost_pid)
                && !saved.activated_pids.contains(&w.pid)
                && saved.below.contains(w)
        })
        .map_or(Bottom, |w| Above(w.id))
}

static CLOSED: Mutex<Option<ClosedZOrder>> = Mutex::new(None);

#[cfg(target_os = "macos")]
pub(super) extern "C" fn record_activated_pid(pid: i32) {
    if let Some(saved) = CLOSED.lock().unwrap().as_mut() {
        saved.activated_pids.insert(pid);
    }
}

pub(super) fn clear() {
    *CLOSED.lock().unwrap() = None;
}

struct Stack {
    layer: i32,
    main_id: i64,
    windows: Vec<WindowEntry>,
}

impl Stack {
    fn closed(mut self, my_pid: i32) -> Option<ClosedZOrder> {
        self.windows
            .retain(|w| w.id == self.main_id || w.pid != my_pid);
        let index = self.windows.iter().position(|w| w.id == self.main_id)?;
        Some(ClosedZOrder {
            layer: self.layer,
            was_top: index == 0,
            below: self.windows.split_off(index + 1),
            activated_pids: HashSet::new(),
        })
    }
}

async fn on_main(
    main: &WebviewWindow,
    operation: fn(&WebviewWindow) -> tauri::Result<()>,
) -> tauri::Result<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let window = main.clone();
    main.run_on_main_thread(move || {
        let _ = tx.send(operation(&window));
    })?;
    rx.await.map_err(|_| tauri::Error::FailedToReceiveMessage)?
}

#[cfg(not(target_os = "linux"))]
pub(super) async fn capture(main: &WebviewWindow) -> tauri::Result<()> {
    on_main(main, |window| {
        let stack = platform::stack(window)?;
        *CLOSED.lock().unwrap() = stack.closed(std::process::id() as i32);
        Ok(())
    })
    .await
}

pub(super) async fn reopen(main: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(not(target_os = "linux"))]
    return on_main(main, |window| {
        let my_pid = std::process::id() as i32;
        let mut stack = platform::stack(window)?;
        stack.windows.retain(|w| w.pid != my_pid);
        let frontmost = platform::frontmost_pid();
        let placement = {
            let guard = CLOSED.lock().unwrap();
            let saved = guard.as_ref().filter(|s| s.layer == stack.layer);
            plan_reopen_order(saved, &stack.windows, my_pid, frontmost)
        };
        platform::order(window, placement)
    })
    .await;

    #[cfg(target_os = "linux")]
    on_main(main, |window| {
        use gtk::prelude::{GtkWindowExt, WidgetExt};
        let gtk = window.gtk_window()?;
        gtk.set_focus_on_map(false);
        gtk.show_all();
        Ok(())
    })
    .await
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::c_void;

    unsafe extern "C" {
        fn ah_inbox_stack(
            number: i64,
            layer: *mut i32,
            context: *mut c_void,
            append: extern "C" fn(*mut c_void, i64, i32),
        ) -> bool;
        fn ah_inbox_frontmost_pid() -> i32;
        fn ah_inbox_order(window: *mut c_void, above: bool, relative_to: i64);
    }

    pub(super) fn stack(window: &WebviewWindow) -> tauri::Result<Stack> {
        extern "C" fn append(context: *mut c_void, id: i64, pid: i32) {
            // SAFETY: Swift calls back synchronously with the vector below.
            let windows = unsafe { &mut *context.cast::<Vec<WindowEntry>>() };
            windows.push(WindowEntry { id, pid });
        }

        // SAFETY: the window and its NSWindow are live on the UI thread.
        let native = unsafe { &*window.ns_window()?.cast::<objc2_app_kit::NSWindow>() };
        let main_id = native.windowNumber() as i64;
        let mut layer = native.level() as i32;
        let mut windows = Vec::new();
        // SAFETY: neither the callback nor its context escapes this call.
        let context = std::ptr::from_mut(&mut windows).cast();
        if !unsafe { ah_inbox_stack(main_id, &mut layer, context, append) } {
            return Err(std::io::Error::other("could not read the on-screen window list").into());
        }
        Ok(Stack {
            layer,
            main_id,
            windows,
        })
    }

    pub(super) fn frontmost_pid() -> i32 {
        // SAFETY: NSWorkspace is queried on the UI thread.
        unsafe { ah_inbox_frontmost_pid() }
    }

    pub(super) fn order(window: &WebviewWindow, placement: ReopenPlacement) -> tauri::Result<()> {
        use ReopenPlacement::*;
        let (above, relative_to) = match placement {
            Top => (true, 0),
            Above(id) => (true, id),
            Below(id) => (false, id),
            Bottom => (false, 0),
        };
        // SAFETY: the UI thread owns the NSWindow throughout the call.
        unsafe { ah_inbox_order(window.ns_window()?, above, relative_to) };
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

    fn pid(hwnd: HWND) -> i32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        pid as i32
    }

    fn layer(hwnd: HWND) -> i32 {
        unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as i32 }
    }

    pub(super) fn stack(window: &WebviewWindow) -> tauri::Result<Stack> {
        let main = window.hwnd()?.0;
        let target = layer(main);
        let mut windows = Vec::new();
        let mut hwnd = unsafe { GetTopWindow(std::ptr::null_mut()) };
        while !hwnd.is_null() {
            if unsafe { IsWindowVisible(hwnd) } != 0 && layer(hwnd) == target {
                windows.push(WindowEntry {
                    id: hwnd as i64,
                    pid: pid(hwnd),
                });
            }
            hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
        }
        Ok(Stack {
            layer: target,
            main_id: main as i64,
            windows,
        })
    }

    pub(super) fn frontmost_pid() -> i32 {
        pid(unsafe { GetForegroundWindow() })
    }

    pub(super) fn order(window: &WebviewWindow, placement: ReopenPlacement) -> tauri::Result<()> {
        use ReopenPlacement::*;
        let hwnd = window.hwnd()?.0;
        // The popup is built with focused(false). Keep Tao's visibility flag in sync
        // so its next hide actually hides the native window.
        window.show()?;
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let after = match placement {
                Top => HWND_TOP,
                Above(id) => GetWindow(id as HWND, GW_HWNDPREV),
                Below(id) => id as HWND,
                Bottom => HWND_BOTTOM,
            };
            if after != hwnd
                && SetWindowPos(
                    hwnd,
                    after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                ) == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ReopenPlacement::*, *};

    const ME: i32 = 1;
    const INBOX: WindowEntry = WindowEntry { id: 10, pid: ME };
    const CURSOR: WindowEntry = WindowEntry { id: 20, pid: 2 };
    const CHROME: WindowEntry = WindowEntry { id: 30, pid: 3 };
    const SAFARI: WindowEntry = WindowEntry { id: 40, pid: 4 };
    const FINDER: i32 = 5;

    fn closed_at_top(activated: &[i32]) -> ClosedZOrder {
        ClosedZOrder {
            was_top: true,
            below: vec![CURSOR, CHROME, SAFARI],
            activated_pids: activated.iter().copied().collect(),
            ..Default::default()
        }
    }

    #[test]
    fn capture_keeps_the_layer_and_ignores_other_windows_of_this_host() {
        let saved = Stack {
            layer: 3,
            main_id: INBOX.id,
            windows: vec![
                WindowEntry { id: 11, pid: ME },
                INBOX,
                CURSOR,
                WindowEntry { id: 12, pid: ME },
                SAFARI,
            ],
        }
        .closed(ME)
        .unwrap();
        assert_eq!(saved.layer, 3);
        assert!(saved.was_top);
        assert_eq!(saved.below, [CURSOR, SAFARI]);
        assert!(saved.activated_pids.is_empty());
    }

    #[test]
    fn stays_at_the_top_without_an_app_switch() {
        let saved = closed_at_top(&[]);
        for frontmost in [ME, 0] {
            assert_eq!(
                plan_reopen_order(Some(&saved), &[SAFARI], ME, frontmost),
                Top
            );
        }
    }

    #[test]
    fn current_app_counts_even_before_the_activation_callback() {
        let saved = closed_at_top(&[]);
        assert_eq!(
            plan_reopen_order(Some(&saved), &[CURSOR, SAFARI], ME, CURSOR.pid),
            Above(SAFARI.id)
        );
    }

    #[test]
    fn stays_behind_all_apps_activated_since_close() {
        let saved = closed_at_top(&[CURSOR.pid, CHROME.pid]);
        for frontmost in [CHROME.pid, ME] {
            assert_eq!(
                plan_reopen_order(Some(&saved), &[CHROME, CURSOR, SAFARI], ME, frontmost),
                Above(SAFARI.id)
            );
        }
    }

    #[test]
    fn desktop_activation_does_not_push_the_inbox_behind_safari() {
        let saved = closed_at_top(&[FINDER]);
        assert_eq!(
            plan_reopen_order(Some(&saved), &[SAFARI], ME, FINDER),
            Above(SAFARI.id)
        );
    }

    #[test]
    fn closing_behind_cursor_preserves_the_original_slot() {
        let saved = Stack {
            layer: 0,
            main_id: INBOX.id,
            windows: vec![CURSOR, INBOX, SAFARI],
        }
        .closed(ME)
        .unwrap();
        assert!(!saved.was_top);
        assert_eq!(
            plan_reopen_order(Some(&saved), &[CURSOR, SAFARI], ME, CURSOR.pid),
            Above(SAFARI.id)
        );
    }

    #[test]
    fn activating_the_only_surviving_window_leaves_no_anchor() {
        let saved = closed_at_top(&[CURSOR.pid]);
        assert_eq!(
            plan_reopen_order(Some(&saved), &[CURSOR], ME, CURSOR.pid),
            Bottom
        );
    }

    #[test]
    fn closed_at_bottom_stays_at_bottom() {
        let saved = ClosedZOrder::default();
        assert_eq!(plan_reopen_order(Some(&saved), &[SAFARI], ME, ME), Bottom);
    }

    #[test]
    fn cold_start_goes_just_under_the_leading_block() {
        let second = WindowEntry { id: 21, ..CURSOR };
        let third = WindowEntry { id: 22, ..CURSOR };
        assert_eq!(
            plan_reopen_order(None, &[CURSOR, second, SAFARI, third], ME, CURSOR.pid),
            Below(second.id)
        );
    }

    #[test]
    fn cold_start_without_a_leading_foreground_window_goes_to_top() {
        for frontmost in [ME, 0, FINDER] {
            assert_eq!(plan_reopen_order(None, &[SAFARI], ME, frontmost), Top);
        }
        assert_eq!(plan_reopen_order(None, &[], ME, CURSOR.pid), Top);
    }

    #[test]
    fn highest_live_anchor_below_the_foreground_block_wins() {
        let saved = closed_at_top(&[]);
        let second = WindowEntry { id: 21, ..CURSOR };
        assert_eq!(
            plan_reopen_order(
                Some(&saved),
                &[CURSOR, second, SAFARI, CHROME],
                ME,
                CURSOR.pid
            ),
            Above(SAFARI.id)
        );
        // Finder has no leading block here. An anchor that moved ahead of its window still counts.
        let finder = WindowEntry {
            id: 50,
            pid: FINDER,
        };
        assert_eq!(
            plan_reopen_order(Some(&saved), &[SAFARI, finder, CHROME], ME, FINDER),
            Above(SAFARI.id)
        );
    }

    #[test]
    fn ignores_reused_window_ids_and_noncontiguous_windows_of_the_active_app() {
        let saved = closed_at_top(&[]);
        let reused = WindowEntry {
            id: SAFARI.id,
            pid: FINDER,
        };
        assert_eq!(
            plan_reopen_order(Some(&saved), &[reused, CURSOR, CHROME], ME, CURSOR.pid),
            Above(CHROME.id)
        );
    }
}
