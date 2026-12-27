//! How long this computer has gone without keyboard or mouse input.
//!
//! The mobile channel delays notifications while the user is active. A locked, dimmed or
//! sleeping display by itself says little about someone who leaves an Agent working.

#[cfg(any(target_os = "linux", test))]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;

/// Seconds since the last keyboard, mouse or trackpad input of the current login session.
///
/// `None` when the platform has no implementation or the system gives no usable answer; callers
/// treat that as "unknown" and fall back to notifying at once.
pub fn secs_since_last_input() -> Option<u64> {
    imp::secs_since_last_input()
}

/// Maps a raw reading to whole seconds. Anything that is not a finite, non-negative number is
/// "unknown".
#[cfg(any(target_os = "macos", test))]
fn whole_secs(raw: f64) -> Option<u64> {
    (raw.is_finite() && raw >= 0.0).then_some(raw as u64)
}

#[cfg(target_os = "macos")]
mod imp {
    /// `kCGEventSourceStateCombinedSessionState`: hardware events plus anything posted into the
    /// session.
    const COMBINED_SESSION_STATE: i32 = 0;
    /// `kCGAnyInputEventType`, i.e. `(CGEventType)~0`.
    const ANY_INPUT_EVENT_TYPE: u32 = u32::MAX;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state_id: i32, event_type: u32) -> f64;
    }

    /// Needs no permission (unlike an event tap) and is cheap: the window server keeps the counter.
    pub fn secs_since_last_input() -> Option<u64> {
        // SAFETY: a plain query with scalar arguments and no pointers.
        let raw = unsafe {
            CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION_STATE, ANY_INPUT_EVENT_TYPE)
        };
        super::whole_secs(raw)
    }
}

#[cfg(any(windows, test))]
fn idle_ticks(now: u32, last: u32) -> u64 {
    u64::from(now.wrapping_sub(last) / 1000)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    pub fn secs_since_last_input() -> Option<u64> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: the struct is writable and sized for the current SDK.
        unsafe {
            (GetLastInputInfo(&mut info) != 0)
                .then(|| super::idle_ticks(GetTickCount(), info.dwTime))
        }
    }
}

/// Xwayland sees only some of the session's input.
#[cfg(any(target_os = "linux", test))]
fn native_x11(display: &str, wayland: &str, session: &str) -> bool {
    !display.is_empty() && wayland.is_empty() && session != "wayland"
}

#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct IdleCache {
    sample: Option<(Option<u64>, Instant)>,
    refreshing: bool,
}

#[cfg(any(target_os = "linux", test))]
impl IdleCache {
    /// Return the advancing clock and reserve at most one refresh. A frozen cached value
    /// would look like new input to the follow-notification check.
    fn read(&mut self, now: Instant) -> (Option<u64>, bool) {
        let (idle, due) = self.sample.map_or((None, true), |(idle, at)| {
            let age = now.duration_since(at);
            (
                idle.map(|secs| secs + age.as_secs()),
                age >= Duration::from_secs(2),
            )
        });
        let refresh = due && !self.refreshing;
        self.refreshing |= refresh;
        (idle, refresh)
    }

    fn finish(&mut self, idle: Option<u64>, now: Instant) {
        self.sample = Some((idle, now));
        self.refreshing = false;
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{linux, IdleCache, Instant};
    use std::sync::{LazyLock, Mutex};

    static CACHE: LazyLock<Mutex<IdleCache>> = LazyLock::new(Mutex::default);

    pub fn secs_since_last_input() -> Option<u64> {
        let (idle, refresh) = CACHE.lock().unwrap().read(Instant::now());
        if refresh {
            std::thread::spawn(|| {
                let sample = linux::sample();
                CACHE.lock().unwrap().finish(sample, Instant::now());
            });
        }
        idle
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod imp {
    pub fn secs_since_last_input() -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_readings_are_unknown() {
        assert_eq!(whole_secs(f64::NAN), None);
        assert_eq!(whole_secs(f64::INFINITY), None);
        assert_eq!(whole_secs(-1.0), None);
    }

    #[test]
    fn usable_readings_are_truncated_to_whole_seconds() {
        assert_eq!(whole_secs(0.0), Some(0));
        assert_eq!(whole_secs(12.9), Some(12));
        assert_eq!(whole_secs(3600.0), Some(3600));
    }

    #[test]
    fn reading_the_system_clock_does_not_panic() {
        let _ = secs_since_last_input();
    }

    #[test]
    fn windows_tick_count_wraps_and_truncates_to_seconds() {
        assert_eq!(idle_ticks(2_999, 1_000), 1);
        assert_eq!(idle_ticks(500, u32::MAX - 1_499), 2);
    }

    #[test]
    fn x11_cannot_report_input_across_a_wayland_session() {
        assert!(native_x11(":0", "", "x11"));
        assert!(native_x11(":1", "", ""));
        assert!(!native_x11("", "", ""));
        assert!(!native_x11(":1", "wayland-0", ""));
        assert!(!native_x11(":0", "", "wayland"));
    }

    #[test]
    fn linux_clock_advances_during_a_single_refresh_and_caches_unknown() {
        let mut cache = IdleCache::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(cache.read(start), (None, true));
        assert_eq!(cache.read(start), (None, false));
        cache.finish(Some(10), start);
        assert_eq!(cache.read(at(1)), (Some(11), false));
        assert_eq!(cache.read(at(2)), (Some(12), true));
        assert_eq!(cache.read(at(4)), (Some(14), false));
        cache.finish(Some(0), at(4));
        assert_eq!(cache.read(at(4)), (Some(0), false));
        assert_eq!(cache.read(at(6)), (Some(2), true));
        cache.finish(None, at(6));
        assert_eq!(cache.read(at(7)), (None, false));
        assert_eq!(cache.read(at(8)), (None, true));
    }
}
