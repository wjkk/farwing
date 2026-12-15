use super::{gui::tr, viewer::ViewerEvent};
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::mpsc;
use winit::event_loop::EventLoopProxy;

unsafe extern "C" {
    fn fw_macos_tray_create(
        callback: unsafe extern "C" fn(c_int, *mut c_void),
        user_data: *mut c_void,
    ) -> *mut c_void;
    fn fw_macos_tray_update(
        handle: *mut c_void,
        show: *const c_char,
        running: bool,
        toggle: *const c_char,
        quit: *const c_char,
        recents: *const c_char,
    );
    fn fw_macos_tray_destroy(handle: *mut c_void);
}

pub(super) enum TrayAction {
    ShowWindow,
    ToggleHost,
    Quit,
    ConnectRecent(usize),
}

struct Callback {
    sender: mpsc::Sender<TrayAction>,
    proxy: EventLoopProxy<ViewerEvent>,
}

unsafe extern "C" fn selected(tag: c_int, data: *mut c_void) {
    let action = match tag {
        1 => TrayAction::ShowWindow,
        2 => TrayAction::ToggleHost,
        3 => TrayAction::Quit,
        100..=104 => TrayAction::ConnectRecent((tag - 100) as usize),
        _ => return,
    };
    // AppKit invokes this synchronously, while MacTray still owns the box.
    let callback = unsafe { &*data.cast::<Callback>() };
    if callback.sender.send(action).is_ok() {
        let _ = callback.proxy.send_event(ViewerEvent::Wake);
    }
}

pub(super) struct MacTray {
    handle: NonNull<c_void>, // !Send and !Sync: AppKit main thread only.
    _callback: Box<Callback>,
    actions: mpsc::Receiver<TrayAction>,
}

impl MacTray {
    pub fn new(proxy: EventLoopProxy<ViewerEvent>) -> Option<Self> {
        let (sender, actions) = mpsc::channel();
        let callback = Box::new(Callback { sender, proxy });
        let data = std::ptr::from_ref(&*callback).cast_mut().cast();
        let handle = NonNull::new(unsafe { fw_macos_tray_create(selected, data) })?;
        Some(Self {
            handle,
            _callback: callback,
            actions,
        })
    }

    pub fn next(&self) -> Option<TrayAction> {
        self.actions.try_recv().ok()
    }

    pub fn update(&self, running: bool, labels: &[String]) {
        let show = CString::new(tr("显示窗口", "Show Window")).unwrap();
        let toggle = CString::new(if running {
            tr("停止被控端", "Stop Host")
        } else {
            tr("启动被控端", "Start Host")
        })
        .unwrap();
        let quit = CString::new(tr("退出", "Quit")).unwrap();
        // JSON escapes embedded NULs, including in user-entered remarks.
        let json = CString::new(serde_json::to_vec(labels).unwrap()).unwrap();
        unsafe {
            fw_macos_tray_update(
                self.handle.as_ptr(),
                show.as_ptr(),
                running,
                toggle.as_ptr(),
                quit.as_ptr(),
                json.as_ptr(),
            );
        }
    }
}

impl Drop for MacTray {
    fn drop(&mut self) {
        // Disconnect the callback before its backing storage is released.
        unsafe { fw_macos_tray_destroy(self.handle.as_ptr()) };
    }
}
