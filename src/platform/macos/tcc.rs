//! macOS TCC permission checks for Screen Recording and Accessibility.
unsafe extern "C" {
    fn fw_macos_screen_capture_preflight() -> bool;
    fn fw_macos_screen_capture_request() -> bool;
    fn fw_macos_accessibility_trusted(prompt: bool) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Permissions {
    pub screen_recording: bool,
    pub accessibility: bool,
}

pub(crate) fn preflight() -> Permissions {
    // SAFETY: read-only TCC preflight queries.
    unsafe {
        Permissions {
            screen_recording: fw_macos_screen_capture_preflight(),
            accessibility: fw_macos_accessibility_trusted(false),
        }
    }
}

pub(crate) fn request_screen_recording() -> bool {
    // SAFETY: triggers standard macOS Screen Recording prompt when not yet granted.
    unsafe { fw_macos_screen_capture_request() }
}

pub(crate) fn request_accessibility() -> bool {
    // SAFETY: triggers standard macOS Accessibility prompt when not yet trusted.
    unsafe { fw_macos_accessibility_trusted(true) }
}
