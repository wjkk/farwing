//! Safe Rust wrapper around the native macOS `WKWebView` Control Center host.

use super::viewer::ViewerEvent;
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use winit::event_loop::EventLoopProxy;

const CONTROL_CENTER_HTML: &[u8] =
    include_bytes!("../../../ui/macos-control-center/dist/index.html");

type MessageCb = unsafe extern "C" fn(ctx: *mut c_void, ptr: *const u8, len: usize);
type ReadyCb = unsafe extern "C" fn(ctx: *mut c_void);

unsafe extern "C" {
    fn fw_macos_webview_create(
        ns_view: *mut c_void,
        html_ptr: *const u8,
        html_len: usize,
        ctx: *mut c_void,
        on_message: MessageCb,
        on_ready: ReadyCb,
    ) -> *mut c_void;
    fn fw_macos_webview_eval_js(handle: *mut c_void, js_ptr: *const u8, js_len: usize);
    fn fw_macos_webview_set_visible(handle: *mut c_void, visible: bool);
    fn fw_macos_webview_destroy(handle: *mut c_void);
    fn fw_macos_apply_unified_chrome(ns_view: *mut c_void);
}

/// Apply Farwing's unified frameless dark obsidian titlebar to any macOS NSView's NSWindow.
pub(crate) unsafe fn apply_unified_chrome(ns_view: *mut c_void) {
    unsafe { fw_macos_apply_unified_chrome(ns_view) };
}

struct BridgeContext {
    inbox: Arc<Mutex<VecDeque<String>>>,
    ready: Arc<AtomicBool>,
    proxy: EventLoopProxy<ViewerEvent>,
}

unsafe extern "C" fn on_js_message(ctx: *mut c_void, ptr: *const u8, len: usize) {
    if ctx.is_null() || ptr.is_null() || len == 0 {
        return;
    }
    let ctx = unsafe { &*(ctx as *const BridgeContext) };
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    if let Ok(text) = std::str::from_utf8(bytes) {
        if let Ok(mut queue) = ctx.inbox.lock() {
            queue.push_back(text.to_owned());
        }
        let _ = ctx.proxy.send_event(ViewerEvent::Wake);
    }
}

unsafe extern "C" fn on_js_ready(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const BridgeContext) };
    ctx.ready.store(true, Ordering::Release);
    let _ = ctx.proxy.send_event(ViewerEvent::Wake);
}

pub(crate) struct MacWebView {
    raw: *mut c_void,
    ctx: *mut BridgeContext,
    inbox: Arc<Mutex<VecDeque<String>>>,
    ready: Arc<AtomicBool>,
    visible: bool,
    last_state_hash: Option<u64>,
}

impl MacWebView {
    /// Attach a frameless `WKWebView` Control Center inside `ns_view`.
    /// Must be called on the macOS AppKit main thread.
    pub(crate) unsafe fn attach(
        ns_view: *mut c_void,
        proxy: EventLoopProxy<ViewerEvent>,
    ) -> Option<Self> {
        if std::env::var("FARWING_LEGACY_UI").as_deref() == Ok("1") {
            return None;
        }
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let ready = Arc::new(AtomicBool::new(false));
        let ctx = Box::into_raw(Box::new(BridgeContext {
            inbox: Arc::clone(&inbox),
            ready: Arc::clone(&ready),
            proxy,
        }));
        let raw = unsafe {
            fw_macos_webview_create(
                ns_view,
                CONTROL_CENTER_HTML.as_ptr(),
                CONTROL_CENTER_HTML.len(),
                ctx.cast(),
                on_js_message,
                on_js_ready,
            )
        };
        if raw.is_null() {
            unsafe { drop(Box::from_raw(ctx)) };
            return None;
        }
        Some(Self {
            raw,
            ctx,
            inbox,
            ready,
            visible: true,
            last_state_hash: None,
        })
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        unsafe { fw_macos_webview_set_visible(self.raw, visible) };
        if visible {
            self.last_state_hash = None;
        }
    }

    pub(crate) fn drain_messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.inbox.lock() {
            while let Some(msg) = queue.pop_front() {
                out.push(msg);
            }
        }
        out
    }

    /// Push a serialized JSON snapshot to JS if it differs from the previous push.
    pub(crate) fn push_state_json(&mut self, json: &str) {
        if !self.is_ready() || !self.visible {
            return;
        }
        let mut hasher = DefaultHasher::new();
        json.hash(&mut hasher);
        let hash = hasher.finish();
        if self.last_state_hash == Some(hash) {
            return;
        }
        self.last_state_hash = Some(hash);
        // Double-encode as a JS string literal and JSON.parse to safely handle U+2028/U+2029/quotes.
        if let Ok(escaped) = serde_json::to_string(json) {
            let js = format!(
                "window.__farwingState&&window.__farwingState(JSON.parse({escaped}));"
            );
            unsafe { fw_macos_webview_eval_js(self.raw, js.as_ptr(), js.len()) };
        }
    }

    pub(crate) fn invalidate_state(&mut self) {
        self.last_state_hash = None;
    }
}

impl Drop for MacWebView {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { fw_macos_webview_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
        if !self.ctx.is_null() {
            unsafe { drop(Box::from_raw(self.ctx)) };
            self.ctx = std::ptr::null_mut();
        }
    }
}
