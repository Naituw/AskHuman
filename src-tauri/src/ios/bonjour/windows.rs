//! A pending registration owns a reference until DNSAPI calls back. Closing Direct while
//! it is pending therefore deregisters a late success and never frees an in-flight request.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use windows_sys::Win32::{
    Foundation::{DNS_REQUEST_PENDING, ERROR_SUCCESS},
    NetworkManagement::Dns::{
        DnsServiceConstructInstance, DnsServiceDeRegister, DnsServiceFreeInstance,
        DnsServiceRegister, DNS_QUERY_REQUEST_VERSION1, DNS_SERVICE_INSTANCE,
        DNS_SERVICE_REGISTER_REQUEST,
    },
    System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW},
};

pub struct BonjourGuard(Arc<Registration>);

struct Registration {
    request: *mut DNS_SERVICE_REGISTER_REQUEST,
    registered: Arc<AtomicBool>,
}

// SAFETY: DNSAPI owns access to the stable request during each operation. Only the
// final owner, after registration completes, can change it for deregistration.
unsafe impl Send for Registration {}
unsafe impl Sync for Registration {}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

impl BonjourGuard {
    pub fn register(mac_id: &str, port: u16) -> Option<Self> {
        let mut hostname = [0; 256];
        let mut len = hostname.len() as u32;
        // SAFETY: len describes the UTF-16 buffer and excludes the terminator on success.
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, hostname.as_mut_ptr(), &mut len) }
            == 0
        {
            return None;
        }
        let host = [hostname[..len as usize].to_vec(), wide(".local")].concat();
        let name = wide(&format!("{mac_id}._askhuman._tcp.local"));
        let id = wide(mac_id);
        // SAFETY: the constructor copies the terminated strings and both TXT pairs.
        let instance = unsafe {
            DnsServiceConstructInstance(
                name.as_ptr(),
                host.as_ptr(),
                null(),
                null(),
                port,
                0,
                0,
                2,
                [windows_sys::w!("id"), windows_sys::w!("v")].as_ptr(),
                [id.as_ptr(), windows_sys::w!("1")].as_ptr(),
            )
        };
        if instance.is_null() {
            return None;
        }
        let request = Box::into_raw(Box::new(DNS_SERVICE_REGISTER_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1,
            pServiceInstance: instance,
            pRegisterCompletionCallback: Some(registered),
            unicastEnabled: 0,
            ..Default::default()
        }));
        let registration = Arc::new(Registration {
            request,
            registered: Arc::new(AtomicBool::new(false)),
        });
        let callback = Arc::into_raw(registration.clone());
        // SAFETY: the callback reference keeps the request and its instance alive. If the
        // operation isn't pending no callback will run, so we release that reference here.
        unsafe {
            (*request).pQueryContext = callback.cast_mut().cast();
            if DnsServiceRegister(request, null_mut()) != DNS_REQUEST_PENDING as u32 {
                drop(Arc::from_raw(callback));
                return None;
            }
        }
        Some(Self(registration))
    }

    pub fn is_registered(&self) -> bool {
        self.0.registered.load(Ordering::Acquire)
    }
}

unsafe extern "system" fn registered(
    status: u32,
    context: *const c_void,
    copy: *const DNS_SERVICE_INSTANCE,
) {
    // SAFETY: one completion per pending registration, with a separately allocated copy.
    let registration = unsafe { Arc::from_raw(context.cast::<Registration>()) };
    if !copy.is_null() {
        unsafe { DnsServiceFreeInstance(copy) };
    }
    registration
        .registered
        .store(status == ERROR_SUCCESS, Ordering::Release);
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: both the listener and registration callback are finished. DNSAPI requires
        // the original request for deregistration, retained until its own completion.
        unsafe {
            if self.registered.load(Ordering::Acquire) {
                (*self.request).pRegisterCompletionCallback = Some(deregistered);
                (*self.request).pQueryContext = self.request.cast();
                if DnsServiceDeRegister(self.request, null_mut()) == DNS_REQUEST_PENDING as u32 {
                    return;
                }
            }
            free_request(self.request);
        }
    }
}

unsafe extern "system" fn deregistered(
    _: u32,
    context: *const c_void,
    copy: *const DNS_SERVICE_INSTANCE,
) {
    // SAFETY: DNSAPI is done with the request and transfers its completion copy to us.
    unsafe {
        if !copy.is_null() {
            DnsServiceFreeInstance(copy);
        }
        free_request(context.cast_mut().cast());
    }
}

unsafe fn free_request(request: *mut DNS_SERVICE_REGISTER_REQUEST) {
    // SAFETY: called exactly once after the last pending operation or a synchronous error.
    let request = unsafe { Box::from_raw(request) };
    unsafe { DnsServiceFreeInstance(request.pServiceInstance) };
}
