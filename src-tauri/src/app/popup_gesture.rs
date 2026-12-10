//! Whether the user is holding the primary button on a popup window.
//!
//! A layout transaction gives way to a drag on its own window: an edge drag, a title-bar drag or a
//! divider drag is the user moving the window, and a frame applied meanwhile fights the user. A button
//! held anywhere else says nothing about this window, so only a press on the window counts, and a
//! window that is not shown cannot be dragged at all.
//!
//! The wait sits on the popup's readiness path (layout, then the page's `ready`, then `PopupReady`),
//! which the daemon watches for `GUI_CONNECT_TIMEOUT_SECS` and answers with dropping the popup. It
//! therefore always ends: once its allowance has passed the transaction goes ahead, and says so in the
//! runtime log.
use std::future::Future;
use std::time::Duration;
use tauri::Window;
use tokio::time::Instant;

/// What one prepare or commit step waits for a drag at most. A transaction waits in each of the two
/// steps, so a layout change is held back for 5 seconds in the worst case: inside the 10 seconds the
/// daemon gives a popup to become ready.
pub(super) const STEP_WAIT: Duration = Duration::from_millis(2500);
/// The work-area reconcile after a drag to another display is not on the readiness path.
pub(super) const RECONCILE_WAIT: Duration = Duration::from_secs(30);
/// How often a held press is looked at again.
const POLL: Duration = Duration::from_millis(20);
/// Shorter waits are routine (a click on the window) and not worth a log line.
const LOG_FROM: Duration = Duration::from_millis(250);
/// The main thread has this long to say where the window is, then the press does not count.
#[cfg(target_os = "macos")]
const MAIN_THREAD_REPLY: Duration = Duration::from_millis(500);
/// Resize edges are grabbed slightly outside the window frame, in points.
#[cfg(any(target_os = "macos", test))]
const EDGE: f64 = 12.0;

/// How a wait for a press on a window ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Waited {
    /// Nothing was pressed on the window.
    Idle,
    /// A press was held and let go after this long.
    Released(Duration),
    /// The press was still held when the allowance ran out.
    Expired(Duration),
}

/// The primary button is down on `window`: the window is shown and the pointer is over it or over
/// its resize edges.
///
/// macOS reads the window frame, so this must run on the main thread there; `popup_preview`'s settle
/// loop does, and `yield_to_press` hops there. Windows and Linux keep the system-wide button state
/// (plus the shown check), which they cannot narrow to the window yet.
#[cfg(target_os = "macos")]
pub(super) fn pressed_on(window: &Window) -> bool {
    use objc2_app_kit::{NSEvent, NSWindow};
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        return false;
    }
    let Ok(pointer) = window.ns_window() else {
        return false;
    };
    // SAFETY: Tauri hands out the live NSWindow of this window, and the caller is on the main thread.
    let native = unsafe { &*(pointer as *const NSWindow) };
    if !native.isVisible() {
        return false;
    }
    let frame = native.frame();
    // The pointer and the frame are both in screen coordinates: points, origin at the bottom left of
    // the primary display, across every display.
    let at = NSEvent::mouseLocation();
    within(
        (
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ),
        (at.x, at.y),
        EDGE,
    )
}

#[cfg(not(target_os = "macos"))]
pub(super) fn pressed_on(window: &Window) -> bool {
    window.is_visible().unwrap_or(false) && super::popup_preview::primary_button_down(window)
}

/// Whether `point` is over `frame` (x, y, width, height) grown by `margin` on every side.
#[cfg(any(target_os = "macos", test))]
fn within(frame: (f64, f64, f64, f64), point: (f64, f64), margin: f64) -> bool {
    let (x, y, width, height) = frame;
    point.0 >= x - margin
        && point.0 <= x + width + margin
        && point.1 >= y - margin
        && point.1 <= y + height + margin
}

async fn pressed_on_async(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        // A button that is not down needs no look at the window, which is the normal case.
        if objc2_app_kit::NSEvent::pressedMouseButtons() & 1 == 0 {
            return false;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let target = window.clone();
        let sent = window.app_handle().run_on_main_thread(move || {
            let _ = tx.send(pressed_on(&target));
        });
        if sent.is_err() {
            return false;
        }
        matches!(
            tokio::time::timeout(MAIN_THREAD_REPLY, rx).await,
            Ok(Ok(true))
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        pressed_on(window)
    }
}

/// Look at `pressed` until it is false or `allowance` has passed. Nothing is polled unless the first
/// look finds a press, so the normal case costs one look.
async fn wait_while<P, F>(mut pressed: P, allowance: Duration, poll: Duration) -> Waited
where
    P: FnMut() -> F,
    F: Future<Output = bool>,
{
    if !pressed().await {
        return Waited::Idle;
    }
    let started = Instant::now();
    loop {
        tokio::time::sleep(poll).await;
        let waited = started.elapsed();
        if !pressed().await {
            return Waited::Released(waited);
        }
        if waited >= allowance {
            return Waited::Expired(waited);
        }
    }
}

/// Give way to a press on `window` for at most `allowance`. `step` names the caller in the log.
pub(super) async fn yield_to_press(window: &Window, step: &str, allowance: Duration) -> Waited {
    let waited = wait_while(|| pressed_on_async(window), allowance, POLL).await;
    log(step, waited);
    waited
}

fn log(step: &str, waited: Waited) {
    let (outcome, took) = match waited {
        Waited::Released(took) if took >= LOG_FROM => ("released", took),
        Waited::Expired(took) => ("expired", took),
        _ => return,
    };
    crate::daemon::lifecycle::log_runtime_event(
        "popup_geometry",
        &format!("gesture_wait_{outcome}_{step}_{}ms", took.as_millis()),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const FRAME: (f64, f64, f64, f64) = (100.0, 200.0, 400.0, 300.0);

    #[test]
    fn a_pointer_over_the_window_is_within() {
        assert!(within(FRAME, (300.0, 350.0), EDGE));
        assert!(within(FRAME, (100.0, 200.0), 0.0));
        assert!(within(FRAME, (500.0, 500.0), 0.0));
    }

    #[test]
    fn the_resize_edges_outside_the_frame_are_within() {
        assert!(within(FRAME, (100.0 - EDGE, 350.0), EDGE));
        assert!(within(FRAME, (500.0 + EDGE, 350.0), EDGE));
        assert!(within(FRAME, (300.0, 200.0 - EDGE), EDGE));
        assert!(within(FRAME, (300.0, 500.0 + EDGE), EDGE));
    }

    #[test]
    fn a_pointer_elsewhere_is_not_within() {
        assert!(!within(FRAME, (100.0 - EDGE - 0.5, 350.0), EDGE));
        assert!(!within(FRAME, (500.0 + EDGE + 0.5, 350.0), EDGE));
        assert!(!within(FRAME, (300.0, 200.0 - EDGE - 0.5), EDGE));
        assert!(!within(FRAME, (300.0, 500.0 + EDGE + 0.5), EDGE));
        // The system menu bar of a display above the window, and another display altogether.
        assert!(!within(FRAME, (300.0, 1500.0), EDGE));
        assert!(!within(FRAME, (-1200.0, 350.0), EDGE));
    }

    #[test]
    fn displays_left_of_and_below_the_primary_have_negative_coordinates() {
        let frame = (-1800.0, -400.0, 600.0, 500.0);
        assert!(within(frame, (-1500.0, -100.0), EDGE));
        assert!(!within(frame, (500.0, -100.0), EDGE));
    }

    #[test]
    fn a_pointer_that_cannot_be_placed_is_not_within() {
        assert!(!within(FRAME, (f64::NAN, 350.0), EDGE));
        assert!(!within(
            (f64::NAN, 200.0, 400.0, 300.0),
            (300.0, 350.0),
            EDGE
        ));
    }

    // A button held in another app, or stuck, shows up here as "nothing is pressed on the window".
    #[tokio::test(start_paused = true)]
    async fn nothing_pressed_does_not_wait() {
        let looks = AtomicUsize::new(0);
        let waited = wait_while(
            || {
                looks.fetch_add(1, Ordering::SeqCst);
                async { false }
            },
            STEP_WAIT,
            POLL,
        )
        .await;
        assert_eq!(waited, Waited::Idle);
        assert_eq!(looks.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_that_is_let_go_ends_the_wait() {
        let looks = AtomicUsize::new(0);
        let waited = wait_while(
            || {
                let look = looks.fetch_add(1, Ordering::SeqCst);
                async move { look < 5 }
            },
            STEP_WAIT,
            POLL,
        )
        .await;
        // Five presses are seen; the sixth look finds the button up after five polls.
        assert_eq!(waited, Waited::Released(POLL * 5));
        assert_eq!(looks.load(Ordering::SeqCst), 6);
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_that_is_never_let_go_expires_instead_of_hanging() {
        let started = Instant::now();
        let waited = wait_while(|| async { true }, STEP_WAIT, POLL).await;
        let Waited::Expired(took) = waited else {
            panic!("expected the allowance to run out, got {waited:?}");
        };
        assert!(took >= STEP_WAIT && took < STEP_WAIT + POLL * 2, "{took:?}");
        assert_eq!(started.elapsed(), took);
    }

    #[test]
    fn the_two_steps_of_a_transaction_fit_the_readiness_watchdog() {
        let watchdog = Duration::from_secs(crate::daemon::request::GUI_CONNECT_TIMEOUT_SECS);
        // Prepare and commit each wait once, and the page needs the rest of the budget to lay out
        // and report ready.
        assert!(STEP_WAIT * 2 <= watchdog / 2);
    }
}
