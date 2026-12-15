//! macOS `NSPasteboard` clipboard access.
unsafe extern "C" {
    fn fw_macos_clipboard_change_count() -> i64;
    fn fw_macos_clipboard_read_text(out_ptr: *mut *mut u8, out_len: *mut usize) -> bool;
    fn fw_macos_clipboard_write_text(ptr: *const u8, len: usize) -> bool;
    fn fw_macos_free_buffer(ptr: *mut u8);
}

pub(crate) fn change_count() -> i64 {
    // SAFETY: read-only NSPasteboard query.
    unsafe { fw_macos_clipboard_change_count() }
}

pub(crate) fn read_text() -> Option<String> {
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len: usize = 0;
    // SAFETY: allocates a malloc buffer that we free via fw_macos_free_buffer.
    let ok = unsafe { fw_macos_clipboard_read_text(&mut ptr, &mut len) };
    if !ok || ptr.is_null() {
        return None;
    }
    let text = unsafe {
        let bytes = std::slice::from_raw_parts(ptr, len);
        String::from_utf8_lossy(bytes).into_owned()
    };
    unsafe { fw_macos_free_buffer(ptr) };
    Some(text)
}

pub(crate) fn write_text(text: &str) -> bool {
    // SAFETY: passes valid UTF-8 byte slice to NSPasteboard.
    unsafe { fw_macos_clipboard_write_text(text.as_ptr(), text.len()) }
}
