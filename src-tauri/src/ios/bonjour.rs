//! The instance name and TXT record expose only the opaque computer ID and protocol version.
//! The SRV target uses the system's standard .local mDNS hostname.
#[cfg(any(target_os = "macos", test))]
fn txt_record(mac_id: &str) -> Vec<u8> {
    let mut txt = vec![(3 + mac_id.len()) as u8];
    txt.extend_from_slice(b"id=");
    txt.extend_from_slice(mac_id.as_bytes());
    txt.extend_from_slice(b"\x03v=1");
    txt
}

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::{c_char, c_void, CString};
    use std::ptr::{null, null_mut};

    type Service = *mut c_void;
    type Reply = unsafe extern "C" fn(
        Service,
        u32,
        i32,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
    );
    unsafe extern "C" {
        fn DNSServiceRegister(
            service: *mut Service,
            flags: u32,
            interface: u32,
            name: *const c_char,
            kind: *const c_char,
            domain: *const c_char,
            host: *const c_char,
            port: u16,
            len: u16,
            txt: *const c_void,
            reply: Option<Reply>,
            context: *mut c_void,
        ) -> i32;
        fn DNSServiceRefDeallocate(service: Service);
    }

    pub struct BonjourGuard(Service);
    // SAFETY: the handle has a single owner, no callbacks, and only Drop accesses it.
    unsafe impl Send for BonjourGuard {}
    unsafe impl Sync for BonjourGuard {}

    impl BonjourGuard {
        pub fn is_registered(&self) -> bool {
            true
        }

        pub fn register(mac_id: &str, port: u16) -> Option<Self> {
            let name = CString::new(mac_id).ok()?;
            let txt = super::txt_record(mac_id);
            let mut service = null_mut();
            // SAFETY: dns_sd copies the input buffers during registration.
            let error = unsafe {
                DNSServiceRegister(
                    &mut service,
                    0,
                    0,
                    name.as_ptr(),
                    c"_askhuman._tcp".as_ptr(),
                    null(),
                    null(),
                    port.to_be(),
                    txt.len() as u16,
                    txt.as_ptr().cast(),
                    None,
                    null_mut(),
                )
            };
            if error == 0 {
                Some(Self(service))
            } else {
                None
            }
        }
    }
    impl Drop for BonjourGuard {
        fn drop(&mut self) {
            // SAFETY: constructed only after a successful registration.
            unsafe { DNSServiceRefDeallocate(self.0) }
        }
    }
}
#[cfg(target_os = "macos")]
pub use native::BonjourGuard;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::BonjourGuard;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::BonjourGuard;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub struct BonjourGuard;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
impl BonjourGuard {
    pub fn register(_: &str, _: u16) -> Option<Self> {
        None
    }
    pub fn is_registered(&self) -> bool {
        false
    }
}

#[test]
fn txt_entries_are_length_prefixed() {
    assert_eq!(
        txt_record("abcdefghijklmnopqrstuvwxyz"),
        b"\x1did=abcdefghijklmnopqrstuvwxyz\x03v=1"
    );
}
