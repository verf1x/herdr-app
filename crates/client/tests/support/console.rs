//! Shared by the Windows stand-ins, including peers built directly with rustc.
use std::ffi::c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindowVisible(window: *mut c_void) -> i32;
}

pub fn assert_hidden() {
    // SAFETY: this is our own console. The OS owns the returned handle.
    // A pseudoconsole can have a message-only window, but not a visible one.
    unsafe {
        let window = GetConsoleWindow();
        assert!(
            window.is_null() || IsWindowVisible(window) == 0,
            "a console was visible"
        );
    }
}
