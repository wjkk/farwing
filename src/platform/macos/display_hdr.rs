//! The AppKit thread updates this capability for negotiation and stream control.

unsafe extern "C" {
    fn fw_macos_any_edr() -> bool;
}

pub(crate) fn any_hdr() -> bool {
    unsafe { fw_macos_any_edr() }
}
