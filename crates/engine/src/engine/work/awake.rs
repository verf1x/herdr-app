//! A single idle-sleep assertion for the engine. A display can still sleep.
//! IOKit drops the assertion if the engine dies without running destructors.
use std::ffi::{c_char, c_void};
use std::ptr;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        title: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
    #[cfg(test)]
    fn IOPMAssertionCopyProperties(id: u32) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFRelease(value: *const c_void);
}

pub(super) struct Assertion(u32);

impl Assertion {
    pub(super) fn acquire() -> Option<Self> {
        const UTF8: u32 = 0x0800_0100;
        const ON: u32 = 255;
        let mut id = 0;
        // The two constant strings live through the synchronous IOKit call.
        unsafe {
            let kind = CFStringCreateWithCString(
                ptr::null(),
                c"PreventUserIdleSystemSleep".as_ptr(),
                UTF8,
            );
            if kind.is_null() {
                return None;
            }
            let title = CFStringCreateWithCString(
                ptr::null(),
                c"Herdr Native agent is working".as_ptr(),
                UTF8,
            );
            let held =
                !title.is_null() && IOPMAssertionCreateWithName(kind, ON, title, &mut id) == 0;
            CFRelease(kind);
            if !title.is_null() {
                CFRelease(title);
            }
            held.then_some(Self(id))
        }
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(id: u32) -> bool {
        unsafe {
            let properties = IOPMAssertionCopyProperties(id);
            if properties.is_null() {
                return false;
            }
            CFRelease(properties);
            true
        }
    }

    #[test]
    fn releasing_idle_sleep_on_the_mac_removes_the_assertion() {
        let assertion = Assertion::acquire().unwrap();
        let id = assertion.0;
        assert!(held(id));
        drop(assertion);
        assert!(!held(id));
    }
}
