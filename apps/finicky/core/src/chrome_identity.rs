//! macOS peer PID extraction and Security.framework code signature verification for Google Chrome.

use core_foundation_sys::base::{CFIndex, CFRelease, CFTypeRef, OSStatus};
use core_foundation_sys::dictionary::{
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, CFDictionaryCreate,
};
use core_foundation_sys::number::{kCFNumberIntType, CFNumberCreate};
use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithBytes};
use security_framework_sys::code_signing::{
    kSecGuestAttributePid, SecCodeCheckValidity, SecCodeCopyGuestWithAttributes, SecCodeRef,
    SecRequirementCreateWithString, SecRequirementRef,
};
use std::ffi::c_void;
use std::os::unix::io::RawFd;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const CHROME_REQUIREMENT: &str = concat!(
    r#"identifier "com.google.Chrome" and anchor apple generic and "#,
    r#"certificate 1[field.1.2.840.113635.100.6.2.6] exists and "#,
    r#"certificate leaf[field.1.2.840.113635.100.6.1.13] exists and "#,
    r#"certificate leaf[subject.OU] = "EQHXZ8M8AV""#
);

const ERR_SEC_SUCCESS: OSStatus = 0;
const SEC_CS_DEFAULT_FLAGS: u32 = 0;

// At most one signature check can remain in native code after its caller times out.
static CHROME_SIGNATURE_SLOT: AtomicBool = AtomicBool::new(false);

struct SlotGuard;

impl Drop for SlotGuard {
    fn drop(&mut self) {
        CHROME_SIGNATURE_SLOT.store(false, Ordering::Release);
    }
}

pub fn chrome_peer_pid(fd: RawFd) -> i32 {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    if rc != 0 || uid != unsafe { libc::geteuid() } {
        return -1;
    }

    let mut pid: libc::pid_t = 0;
    let mut length = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let opt_rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast::<c_void>(),
            &mut length,
        )
    };
    if opt_rc != 0 || pid <= 0 {
        return -1;
    }
    pid
}

fn valid_chrome_signature(pid: i32) -> bool {
    unsafe {
        let number = CFNumberCreate(
            ptr::null(),
            kCFNumberIntType,
            (&pid as *const i32).cast::<c_void>(),
        );
        if number.is_null() {
            return false;
        }

        let keys = [kSecGuestAttributePid.cast::<c_void>()];
        let values = [number.cast::<c_void>()];
        let attributes = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if attributes.is_null() {
            CFRelease(number as CFTypeRef);
            return false;
        }

        let mut code: SecCodeRef = ptr::null_mut();
        let mut requirement: SecRequirementRef = ptr::null_mut();
        let mut req_str = ptr::null();

        let mut status = SecCodeCopyGuestWithAttributes(
            ptr::null_mut(),
            attributes,
            SEC_CS_DEFAULT_FLAGS,
            &mut code,
        );

        if status == ERR_SEC_SUCCESS {
            req_str = CFStringCreateWithBytes(
                ptr::null(),
                CHROME_REQUIREMENT.as_ptr(),
                CHROME_REQUIREMENT.len() as CFIndex,
                kCFStringEncodingUTF8,
                0,
            );
            if req_str.is_null() {
                status = -1;
            } else {
                status =
                    SecRequirementCreateWithString(req_str, SEC_CS_DEFAULT_FLAGS, &mut requirement);
            }
        }

        if status == ERR_SEC_SUCCESS {
            status = SecCodeCheckValidity(code, SEC_CS_DEFAULT_FLAGS, requirement);
        }

        if !requirement.is_null() {
            CFRelease(requirement as CFTypeRef);
        }
        if !req_str.is_null() {
            CFRelease(req_str as CFTypeRef);
        }
        if !code.is_null() {
            CFRelease(code as CFTypeRef);
        }
        CFRelease(attributes as CFTypeRef);
        CFRelease(number as CFTypeRef);

        status == ERR_SEC_SUCCESS
    }
}

pub fn verify_chrome_signature(pid: i32, timeout: Duration) -> bool {
    if timeout.is_zero() {
        return false;
    }
    if CHROME_SIGNATURE_SLOT
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return false;
    }
    let (tx, rx) = mpsc::sync_channel::<bool>(1);
    let spawned = thread::Builder::new()
        .name("chrome-sig-verify".to_string())
        .spawn(move || {
            let _guard = SlotGuard;
            let valid = valid_chrome_signature(pid);
            let _ = tx.send(valid);
        });
    if spawned.is_err() {
        CHROME_SIGNATURE_SLOT.store(false, Ordering::Release);
        return false;
    }
    rx.recv_timeout(timeout).unwrap_or(false)
}
