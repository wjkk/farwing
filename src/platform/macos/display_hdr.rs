//! The AppKit thread updates this capability for negotiation and stream control.

unsafe extern "C" {
    fn fw_macos_any_edr() -> bool;
    fn fw_macos_display_is_hdr(display_id: u32) -> bool;
}

pub(crate) fn is_hdr(display_id: u32) -> bool {
    unsafe { fw_macos_display_is_hdr(display_id) }
}

pub(crate) fn any_hdr() -> bool {
    unsafe { fw_macos_any_edr() }
}
