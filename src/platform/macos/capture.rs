//! ScreenCaptureKit display video (zero-copy CVPixelBuffer) and system audio capture.
use anyhow::{Context, Result};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc;

type VideoCb = unsafe extern "C" fn(*mut c_void, *mut c_void, i64, u32, u32);
type AudioCb = unsafe extern "C" fn(*mut c_void, *const f32, usize);

unsafe extern "C" {
    fn fw_sc_capture_start(
        display_id: u32,
        width: u32,
        height: u32,
        fps: u32,
        show_cursor: bool,
        capture_audio: bool,
        video_cb: VideoCb,
        audio_cb: Option<AudioCb>,
        user_ctx: *mut c_void,
    ) -> *mut c_void;
    fn fw_sc_capture_stop_and_destroy(handle: *mut c_void);
    fn fw_cv_pixel_buffer_release(cv_pixel_buffer: *mut c_void);
}

/// Owned `CVPixelBufferRef` retained from ScreenCaptureKit; released via `CFRelease` on drop.
pub(crate) struct CvPixelBuffer {
    raw: NonNull<c_void>,
    pub width: u32,
    pub height: u32,
    pub pts_100ns: i64,
}

// CVPixelBufferRef is thread-safe for passing between capture GCD queue and encoder thread.
unsafe impl Send for CvPixelBuffer {}

impl CvPixelBuffer {
    pub(crate) fn as_ptr(&self) -> *mut c_void {
        self.raw.as_ptr()
    }
}

impl Drop for CvPixelBuffer {
    fn drop(&mut self) {
        // SAFETY: retained by ScreenCaptureKit delegate before crossing FFI.
        unsafe { fw_cv_pixel_buffer_release(self.raw.as_ptr()) };
    }
}

struct CallbackState {
    video_tx: mpsc::SyncSender<CvPixelBuffer>,
    audio_tx: Option<mpsc::SyncSender<Vec<f32>>>,
}

unsafe extern "C" fn on_video_frame(
    ctx: *mut c_void,
    cv_pixel_buffer_retained: *mut c_void,
    pts_100ns: i64,
    width: u32,
    height: u32,
) {
    let Some(raw) = NonNull::new(cv_pixel_buffer_retained) else {
        return;
    };
    let buf = CvPixelBuffer {
        raw,
        width,
        height,
        pts_100ns,
    };
    if ctx.is_null() {
        return;
    }
    // SAFETY: ctx lives until fw_sc_capture_stop_and_destroy joins/stops the SCStream.
    let state = unsafe { &*(ctx.cast::<CallbackState>()) };
    // Drop oldest/new frame if encoder is temporarily busy (never block ScreenCaptureKit queue).
    let _ = state.video_tx.try_send(buf);
}

unsafe extern "C" fn on_audio_samples(
    ctx: *mut c_void,
    interleaved_stereo: *const f32,
    frame_count: usize,
) {
    if ctx.is_null() || interleaved_stereo.is_null() || frame_count == 0 {
        return;
    }
    // SAFETY: ctx lives until fw_sc_capture_stop_and_destroy completes.
    let state = unsafe { &*(ctx.cast::<CallbackState>()) };
    if let Some(tx) = &state.audio_tx {
        let samples = unsafe { std::slice::from_raw_parts(interleaved_stereo, frame_count * 2) };
        let _ = tx.try_send(samples.to_vec());
    }
}

pub(crate) struct CaptureConfig {
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub show_cursor: bool,
    pub capture_audio: bool,
}

pub(crate) struct ScreenCapture {
    raw: NonNull<c_void>,
    // Dropped AFTER fw_sc_capture_stop_and_destroy so GCD callbacks never see freed state.
    _state: Box<CallbackState>,
    pub video_rx: mpsc::Receiver<CvPixelBuffer>,
    pub audio_rx: Option<mpsc::Receiver<Vec<f32>>>,
}

impl ScreenCapture {
    pub(crate) fn start(config: CaptureConfig) -> Result<Self> {
        let (video_tx, video_rx) = mpsc::sync_channel(3);
        let (audio_tx, audio_rx) = if config.capture_audio {
            let (tx, rx) = mpsc::sync_channel(16);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let mut state = Box::new(CallbackState { video_tx, audio_tx });
        let ctx_ptr = (&mut *state as *mut CallbackState).cast::<c_void>();
        let ptr = unsafe {
            fw_sc_capture_start(
                config.display_id,
                config.width,
                config.height,
                config.fps,
                config.show_cursor,
                config.capture_audio,
                on_video_frame,
                config.capture_audio.then_some(on_audio_samples as AudioCb),
                ctx_ptr,
            )
        };
        let raw = NonNull::new(ptr).context(
            "ScreenCaptureKit failed to start (check macOS Screen Recording TCC permission)",
        )?;
        Ok(Self {
            raw,
            _state: state,
            video_rx,
            audio_rx,
        })
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        // SAFETY: stops SCStream synchronously before `_state` is dropped.
        unsafe { fw_sc_capture_stop_and_destroy(self.raw.as_ptr()) };
    }
}
