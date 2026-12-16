//! ScreenCaptureKit display video (zero-copy CVPixelBuffer) and system audio capture,
//! plus the Farwing host `capture` backend facade on macOS.
pub(crate) use crate::media::capture::{Screen, SourceGone};
#[cfg(feature = "publish")]
pub(crate) use crate::media::capture::Source;
use crate::media::video_color::HdrMetadata;
use anyhow::{Context, Result, ensure};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::{Duration, Instant};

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
        format: CaptureFormat,
        video_cb: VideoCb,
        audio_cb: Option<AudioCb>,
        user_ctx: *mut c_void,
    ) -> *mut c_void;
    fn fw_sc_capture_stop_and_destroy(handle: *mut c_void);
    fn fw_sc_capture_failed(handle: *mut c_void) -> bool;
    fn fw_cv_pixel_buffer_retain(cv_pixel_buffer: *mut c_void) -> *mut c_void;
    fn fw_cv_pixel_buffer_release(cv_pixel_buffer: *mut c_void);
    fn fw_macos_session_locked() -> i32;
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

impl Clone for CvPixelBuffer {
    fn clone(&self) -> Self {
        // SAFETY: self.raw is a valid CVPixelBufferRef; CFRetain bumps its refcount.
        let retained = unsafe { fw_cv_pixel_buffer_retain(self.raw.as_ptr()) };
        let raw = NonNull::new(retained).expect("CFRetain returned null for valid CVPixelBuffer");
        Self {
            raw,
            width: self.width,
            height: self.height,
            pts_100ns: self.pts_100ns,
        }
    }
}

impl CvPixelBuffer {
    pub(crate) fn from_retained(raw: NonNull<c_void>, width: u32, height: u32, pts_100ns: i64) -> Self {
        Self {
            raw,
            width,
            height,
            pts_100ns,
        }
    }

    pub(crate) fn as_ptr(&self) -> *mut c_void {
        self.raw.as_ptr()
    }
}

impl Drop for CvPixelBuffer {
    fn drop(&mut self) {
        // SAFETY: retained by ScreenCaptureKit delegate or Clone before crossing FFI.
        unsafe { fw_cv_pixel_buffer_release(self.raw.as_ptr()) };
    }
}

struct CallbackState {
    video_tx: mpsc::SyncSender<CvPixelBuffer>,
    audio_tx: Option<mpsc::SyncSender<Vec<f32>>>,
    publish_loopback: bool,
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
    let samples = unsafe { std::slice::from_raw_parts(interleaved_stereo, frame_count * 2) };
    if state.publish_loopback {
        super::loopback::publish_pcm(samples, Instant::now());
    }
    if let Some(tx) = &state.audio_tx {
        let _ = tx.try_send(samples.to_vec());
    }
}

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureFormat {
    Nv12 = 0,
    P010 = 1,
    Bgra = 2,
}

#[derive(Clone, Copy)]
pub(crate) struct CaptureConfig {
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub show_cursor: bool,
    pub capture_audio: bool,
    format: CaptureFormat,
}

pub(crate) struct ScreenCapture {
    raw: NonNull<c_void>,
    // Dropped AFTER fw_sc_capture_stop_and_destroy so GCD callbacks never see freed state.
    _state: Box<CallbackState>,
    pub video_rx: mpsc::Receiver<CvPixelBuffer>,
    #[allow(dead_code)]
    pub audio_rx: Option<mpsc::Receiver<Vec<f32>>>,
}

impl ScreenCapture {
    #[allow(dead_code)]
    pub(crate) fn start(config: CaptureConfig) -> Result<Self> {
        Self::start_inner(config, false)
    }

    pub(crate) fn start_with_loopback(config: CaptureConfig) -> Result<Self> {
        Self::start_inner(config, true)
    }

    fn start_inner(config: CaptureConfig, publish_loopback: bool) -> Result<Self> {
        let (video_tx, video_rx) = mpsc::sync_channel(3);
        let (audio_tx, audio_rx) = if config.capture_audio && !publish_loopback {
            let (tx, rx) = mpsc::sync_channel(16);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let mut state = Box::new(CallbackState {
            video_tx,
            audio_tx,
            publish_loopback,
        });
        let ctx_ptr = (&mut *state as *mut CallbackState).cast::<c_void>();
        let want_audio = config.capture_audio || publish_loopback;
        let ptr = unsafe {
            fw_sc_capture_start(
                config.display_id,
                config.width,
                config.height,
                config.fps,
                config.show_cursor,
                want_audio,
                config.format,
                on_video_frame,
                want_audio.then_some(on_audio_samples as AudioCb),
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

// ---- Farwing Host Capture Facade ----

/// Logical GPU device handle on macOS (unified-memory Apple Silicon / VideoToolbox).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Device;

impl Device {
    pub(crate) fn is_removed(&self) -> bool {
        false
    }
}

pub(crate) fn create_device(_adapter: u64) -> Result<(Device, ())> {
    Ok((Device, ()))
}

pub(crate) fn screens() -> Result<Vec<Screen>> {
    super::display::active_screens()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct EncodingAdapter {
    #[serde(default)]
    pub id: Option<crate::media::selection::GpuId>,
    pub luid: u64,
    pub vendor: u32,
    pub name: String,
    /// User-mode driver version; 0 when unknown.
    #[serde(default)]
    pub driver: u64,
}

pub(crate) fn encoding_adapters() -> Result<Vec<EncodingAdapter>> {
    Ok(vec![EncodingAdapter {
        id: None,
        luid: 1,
        vendor: 0x106b, // Apple
        name: "Apple VideoToolbox".to_owned(),
        driver: 0,
    }])
}

/// Query macOS login/screen lock status via CoreGraphics `CGSessionCopyCurrentDictionary`.
pub(crate) fn session_locked() -> Option<bool> {
    match unsafe { fw_macos_session_locked() } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub(crate) fn warm_up(_adapters: &[u64]) {}

pub(crate) fn keep_for_reconnect(_adapter: u64, _device: Device) {}

#[derive(Clone)]
pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub texture: CvPixelBuffer,
    pub captured: Instant,
    pub is_new: bool,
    pub hdr_metadata: Option<HdrMetadata>,
}

pub(crate) struct Desktop {
    pub device: Device,
    pub screen: Screen,
    pub generation: u64,
    pub available: bool,
    display_id: u32,
    cursor_shown: bool,
    capture_size: (u32, u32),
    format: CaptureFormat,
    stream: Option<ScreenCapture>,
    last_refresh: Instant,
}

impl Desktop {
    pub(crate) fn open_selected(screen: &Screen) -> Result<Self> {
        let display_id = super::display::cg_display_id(screen)
            .context("invalid macOS display identifier")?;
        let active = super::display::active_screens()?;
        let current = active
            .into_iter()
            .find(|s| super::display::cg_display_id(s) == Some(display_id))
            .ok_or(SourceGone)?;
        let cap_size = (current.width.min(3840), current.height.min(2160));
        let stream = if super::tcc::preflight().screen_recording {
            Some(ScreenCapture::start_with_loopback(CaptureConfig {
                display_id,
                width: cap_size.0,
                height: cap_size.1,
                fps: current.fps.clamp(30, 120),
                show_cursor: true,
                capture_audio: true,
                format: CaptureFormat::Nv12,
            })?)
        } else {
            None
        };
        Ok(Self {
            device: Device,
            screen: current,
            generation: 1,
            available: stream.is_some(),
            display_id,
            cursor_shown: true,
            capture_size: cap_size,
            format: CaptureFormat::Nv12,
            stream,
            last_refresh: Instant::now(),
        })
    }

    pub(crate) fn hdr_available(&self) -> bool {
        self.format != CaptureFormat::Bgra && super::display_hdr::is_hdr(self.display_id)
    }

    pub(crate) fn backend_name(&self) -> &'static str {
        "ScreenCaptureKit"
    }

    pub(crate) fn next(
        &mut self,
        timeout_ms: u32,
        _tier: crate::media::geometry::Tier,
        cursor: bool,
        hdr: bool,
        maximum: (u32, u32),
    ) -> Result<Option<Frame>> {
        if self.last_refresh.elapsed() >= Duration::from_secs(2) {
            self.last_refresh = Instant::now();
            let active = super::display::active_screens()?;
            let current = active
                .into_iter()
                .find(|s| super::display::cg_display_id(s) == Some(self.display_id))
                .ok_or(SourceGone)?;
            if current.width != self.screen.width
                || current.height != self.screen.height
                || current.hdr != self.screen.hdr
            {
                self.stream = None;
                self.format = CaptureFormat::Nv12;
                self.generation = self.generation.wrapping_add(1);
            }
            self.screen = current;
        }

        let target_size = (
            self.screen.width.min(maximum.0.max(2)),
            self.screen.height.min(maximum.1.max(2)),
        );
        if let Some(stream) = &self.stream
            && unsafe { fw_sc_capture_failed(stream.raw.as_ptr()) }
        {
            self.stream = None;
            if self.format == CaptureFormat::P010 {
                self.format = CaptureFormat::Bgra;
            }
        }
        let format = if self.format == CaptureFormat::Bgra {
            CaptureFormat::Bgra
        } else if hdr && self.hdr_available() {
            CaptureFormat::P010
        } else {
            CaptureFormat::Nv12
        };
        if self.stream.is_none()
            || self.cursor_shown != cursor
            || self.capture_size != target_size
            || self.format != format
        {
            if !super::tcc::preflight().screen_recording {
                self.available = false;
                std::thread::sleep(Duration::from_millis(u64::from(timeout_ms.min(50))));
                return Ok(None);
            }
            self.stream = None;
            let mut config = CaptureConfig {
                display_id: self.display_id,
                width: target_size.0,
                height: target_size.1,
                fps: self.screen.fps.clamp(30, 120),
                show_cursor: cursor,
                capture_audio: true,
                format,
            };
            let started = match ScreenCapture::start_with_loopback(config) {
                Err(_) if format == CaptureFormat::P010 => {
                    config.format = CaptureFormat::Bgra;
                    ScreenCapture::start_with_loopback(config)?
                }
                result => result?,
            };
            self.format = config.format;
            self.stream = Some(started);
            self.cursor_shown = cursor;
            self.capture_size = target_size;
            self.available = true;
            self.generation = self.generation.wrapping_add(1);
        }

        let stream = self.stream.as_ref().context("ScreenCaptureKit stream missing")?;
        let wait = Duration::from_millis(u64::from(timeout_ms.max(1)));
        match stream.video_rx.recv_timeout(wait) {
            Ok(mut latest) => {
                // Drain any queued older frames to minimize glass-to-glass latency.
                while let Ok(newer) = stream.video_rx.try_recv() {
                    latest = newer;
                }
                ensure!(latest.width > 0 && latest.height > 0, "empty ScreenCaptureKit frame");
                self.available = true;
                Ok(Some(Frame {
                    width: latest.width,
                    height: latest.height,
                    texture: latest,
                    captured: Instant::now(),
                    is_new: true,
                    hdr_metadata: None,
                }))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.stream = None;
                self.available = false;
                Ok(None)
            }
        }
    }
}
