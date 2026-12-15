//! macOS `NSPasteboard` clipboard access.
unsafe extern "C" {
    fn fw_macos_clipboard_change_count() -> i64;
    fn fw_macos_clipboard_read_text(out_ptr: *mut *mut u8, out_len: *mut usize) -> bool;
    fn fw_macos_clipboard_write_text(ptr: *const u8, len: usize) -> bool;
    fn fw_macos_clipboard_read_image_png(out_ptr: *mut *mut u8, out_len: *mut usize) -> bool;
    fn fw_macos_clipboard_write_image_png(ptr: *const u8, len: usize) -> bool;
    fn fw_macos_clipboard_read_file_urls(out_ptr: *mut *mut u8, out_len: *mut usize) -> bool;
    fn fw_macos_clipboard_write_file_urls(ptr: *const u8, len: usize) -> bool;
    fn fw_macos_free_buffer(ptr: *mut u8);
}

pub(crate) fn change_count() -> i64 {
    // SAFETY: read-only NSPasteboard query.
    unsafe { fw_macos_clipboard_change_count() }
}

fn read(reader: unsafe extern "C" fn(*mut *mut u8, *mut usize) -> bool) -> Option<Vec<u8>> {
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len: usize = 0;
    // SAFETY: allocates a malloc buffer that we free via fw_macos_free_buffer.
    let ok = unsafe { reader(&mut ptr, &mut len) };
    if !ok || ptr.is_null() {
        return None;
    }
    // SAFETY: all three readers return a malloc allocation containing len bytes.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len).to_vec() };
    unsafe { fw_macos_free_buffer(ptr) };
    Some(bytes)
}

pub(crate) fn read_text() -> Option<String> {
    String::from_utf8(read(fw_macos_clipboard_read_text)?).ok()
}

pub(crate) fn read_image_png() -> Option<Vec<u8>> {
    read(fw_macos_clipboard_read_image_png)
}

pub(crate) fn write_image_png(png: &[u8]) -> bool {
    // SAFETY: the native bridge copies the bytes during the call.
    unsafe { fw_macos_clipboard_write_image_png(png.as_ptr(), png.len()) }
}

pub(crate) fn read_file_urls() -> Option<String> {
    String::from_utf8(read(fw_macos_clipboard_read_file_urls)?).ok()
}

pub(crate) fn write_file_urls(paths: &str) -> bool {
    // SAFETY: the native bridge copies the UTF-8 string during the call.
    unsafe { fw_macos_clipboard_write_file_urls(paths.as_ptr(), paths.len()) }
}

pub(crate) fn write_text(text: &str) -> bool {
    // SAFETY: passes valid UTF-8 byte slice to NSPasteboard.
    unsafe { fw_macos_clipboard_write_text(text.as_ptr(), text.len()) }
}
