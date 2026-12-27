//! These probes run on the idle cache's worker. Neither needs a GTK event loop.

use std::ffi::{c_char, c_int, c_ulong, c_void};

pub(super) fn sample() -> Option<u64> {
    mutter().or_else(|| {
        let display = std::env::var("DISPLAY").ok()?;
        let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if super::native_x11(&display, &wayland, &session) {
            x11()
        } else {
            None
        }
    })
}

fn mutter() -> Option<u64> {
    const INTERFACE: &str = "org.gnome.Mutter.IdleMonitor";
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let reply = bus
        .call_sync(
            Some(INTERFACE),
            "/org/gnome/Mutter/IdleMonitor/Core",
            INTERFACE,
            "GetIdletime",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            500,
            gio::Cancellable::NONE,
        )
        .ok()?;
    let (millis,) = reply.get::<(u64,)>()?;
    Some(seconds(millis))
}

// Mutter returns uint64 and Xlib returns unsigned long.
fn seconds(millis: impl Into<u64>) -> u64 {
    millis.into() / 1000
}

#[repr(C)]
#[derive(Default)]
struct XScreenSaverInfo {
    window: c_ulong,
    state: c_int,
    kind: c_int,
    til_or_since: c_ulong,
    idle: c_ulong,
    event_mask: c_ulong,
}

#[link(name = "X11")]
unsafe extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut c_void;
    fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
    fn XCloseDisplay(display: *mut c_void) -> c_int;
}

type Query = unsafe extern "C" fn(*mut c_void, c_ulong, *mut XScreenSaverInfo) -> c_int;

fn x11() -> Option<u64> {
    // The screen saver extension is optional even where Xlib itself is present.
    // SAFETY: keep libXss loaded until XCloseDisplay has run its extension cleanup.
    unsafe {
        let library = libc::dlopen(c"libXss.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if library.is_null() {
            return None;
        }
        let symbol = libc::dlsym(library, c"XScreenSaverQueryInfo".as_ptr());
        let idle = if symbol.is_null() {
            None
        } else {
            query_idle(std::mem::transmute::<*mut c_void, Query>(symbol))
        };
        libc::dlclose(library);
        idle
    }
}

fn query_idle(query: Query) -> Option<u64> {
    // SAFETY: each probe opens and closes its own connection on this thread.
    unsafe {
        let display = XOpenDisplay(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let mut info = XScreenSaverInfo::default();
        let ok = query(display, XDefaultRootWindow(display), &mut info);
        XCloseDisplay(display);
        (ok != 0).then_some(seconds(info.idle))
    }
}
