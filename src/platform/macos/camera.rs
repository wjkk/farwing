//! AVFoundation camera inventory and latest-frame capture.
use super::capture::{CvPixelBuffer, Device, Frame, Source, SourceGone};
use super::source::FrameSource;
use crate::media::camera::{Camera, Control, ControlState, Mode, PixelFormat, Spec};
use anyhow::{Context, Result, ensure};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::NonNull;
use std::time::Instant;

unsafe extern "C" {
    fn fw_macos_camera_list(
        ctx: *mut c_void,
        visit: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, u32, u32, u32, u32),
    );
    fn fw_macos_camera_control(id: *const c_char, kind: u32, write: bool, auto: *mut bool) -> bool;
    fn fw_macos_camera_open(
        id: *const c_char,
        width: u32,
        height: u32,
        numerator: i32,
        denominator: u32,
        full_range: bool,
    ) -> *mut c_void;
    fn fw_macos_camera_next(
        handle: *mut c_void,
        timeout: u32,
        width: *mut u32,
        height: *mut u32,
        timestamp: *mut i64,
        available: *mut bool,
    ) -> *mut c_void;
    fn fw_macos_camera_close(handle: *mut c_void);
}

unsafe extern "C" fn visit(
    ctx: *mut c_void,
    id: *const c_char,
    name: *const c_char,
    width: u32,
    height: u32,
    numerator: u32,
    denominator: u32,
) {
    if id.is_null() || width == 0 || height == 0 || numerator == 0 || denominator == 0 {
        return;
    }
    // Discovery calls us synchronously with borrowed UTF-8 strings.
    let cameras = unsafe { &mut *ctx.cast::<Vec<Camera>>() };
    let Ok(id) = unsafe { CStr::from_ptr(id) }.to_str() else {
        return;
    };
    if id.is_empty() {
        return;
    }
    let camera = match cameras.iter_mut().find(|camera| camera.id == id) {
        Some(camera) => camera,
        None => {
            let name = if name.is_null() {
                id.into()
            } else {
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            };
            cameras.push(Camera {
                id: id.into(),
                name,
                modes: Vec::new(),
                unavailable: None,
                controls: Vec::new(),
            });
            cameras.last_mut().unwrap()
        }
    };
    // Equivalent CMTime durations can have different timescales.
    let (mut gcd, mut remainder) = (numerator, denominator);
    while remainder != 0 {
        (gcd, remainder) = (remainder, gcd % remainder);
    }
    let mode = Mode {
        width,
        height,
        fps_numerator: numerator / gcd,
        fps_denominator: denominator / gcd,
        // AVCaptureVideoDataOutput converts the selected format to NV12.
        format: PixelFormat::Nv12,
    };
    if !camera.modes.contains(&mode) {
        camera.modes.push(mode);
    }
}

pub(crate) fn list() -> Result<Vec<Camera>> {
    let mut cameras = Vec::<Camera>::new();
    unsafe { fw_macos_camera_list(std::ptr::from_mut(&mut cameras).cast(), visit) };
    for camera in &mut cameras {
        camera.controls = controls(&camera.id)?;
    }
    Ok(cameras)
}

pub(crate) fn default_adapter() -> Result<u64> {
    Ok(1)
}

const CONTROLS: [Control; 3] = [Control::Focus, Control::Exposure, Control::WhiteBalance];

pub(crate) fn controls(camera: &str) -> Result<Vec<ControlState>> {
    let id = CString::new(camera)?;
    let mut states = Vec::new();
    for (kind, control) in CONTROLS.into_iter().enumerate() {
        let mut auto = false;
        if unsafe { fw_macos_camera_control(id.as_ptr(), kind as u32, false, &mut auto) } {
            // Locking keeps the current value. Only the auto switch is adjustable.
            states.push(ControlState {
                control,
                minimum: 0,
                maximum: 0,
                step: 1,
                default: 0,
                value: 0,
                can_auto: true,
                auto,
            });
        }
    }
    Ok(states)
}

pub(crate) fn set_control(
    camera_id: &str,
    control: Control,
    value: i32,
    mut auto: bool,
) -> Result<()> {
    let id = CString::new(camera_id)?;
    let kind = CONTROLS
        .iter()
        .position(|c| *c == control)
        .context("unsupported camera control")?;
    ensure!(
        value == 0,
        "camera supports only locking or continuous adjustment"
    );
    ensure!(
        unsafe { fw_macos_camera_control(id.as_ptr(), kind as u32, true, &mut auto) },
        "camera control unavailable"
    );
    Ok(())
}

pub(super) struct Capture {
    raw: NonNull<c_void>,
    spec: Spec,
    available: bool,
}

impl Capture {
    pub(super) fn open(spec: &Spec) -> Result<Self> {
        let id = CString::new(spec.camera.as_str())?;
        let mode = spec.mode;
        ensure!(
            mode.format == PixelFormat::Nv12 && mode.fps_numerator > 0 && mode.fps_denominator > 0,
            "invalid AVFoundation camera mode"
        );
        let handle = unsafe {
            fw_macos_camera_open(
                id.as_ptr(),
                mode.width,
                mode.height,
                mode.fps_numerator.try_into()?,
                mode.fps_denominator,
                spec.color.full_range.unwrap_or(false),
            )
        };
        Ok(Self {
            raw: NonNull::new(handle)
                .context("camera unavailable or missing macOS Camera permission")?,
            spec: spec.clone(),
            available: true,
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { fw_macos_camera_close(self.raw.as_ptr()) };
    }
}

impl FrameSource for Capture {
    fn device(&self) -> &Device {
        &Device
    }
    fn generation(&self) -> u64 {
        1
    }
    fn available(&self) -> bool {
        self.available
    }
    fn hdr_available(&self) -> bool {
        false
    }
    fn backend_name(&self) -> &'static str {
        "AVFoundation"
    }
    fn descriptor(&self) -> Source {
        Source::Camera(self.spec.clone())
    }
    fn next(
        &mut self,
        timeout: u32,
        _tier: crate::media::geometry::Tier,
        _cursor: bool,
        _hdr: bool,
        _maximum: (u32, u32),
    ) -> Result<Option<Frame>> {
        let (mut width, mut height, mut pts) = (0, 0, 0);
        let raw = unsafe {
            fw_macos_camera_next(
                self.raw.as_ptr(),
                timeout,
                &mut width,
                &mut height,
                &mut pts,
                &mut self.available,
            )
        };
        if !self.available {
            return Err(SourceGone.into());
        }
        Ok(NonNull::new(raw).map(|image| Frame {
            width,
            height,
            texture: CvPixelBuffer::from_retained(image, width, height, pts),
            captured: Instant::now(),
            is_new: true,
            hdr_metadata: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discovery_and_deduplicates_devices_and_fractional_rates() {
        let mut cameras = Vec::<Camera>::new();
        let ctx = std::ptr::from_mut(&mut cameras).cast();
        unsafe {
            for (n, d) in [(30000, 1001), (60000, 2002), (30, 1), (60, 0)] {
                visit(ctx, c"a".as_ptr(), c"相机".as_ptr(), 1920, 1080, n, d);
            }
            visit(ctx, c"b".as_ptr(), c"相机".as_ptr(), 1280, 720, 60, 1);
            visit(ctx, c"".as_ptr(), c"".as_ptr(), 640, 480, 30, 1);
        }
        assert_eq!(cameras.len(), 2);
        assert_eq!(cameras[0].name, "相机");
        assert_eq!(cameras[0].modes.len(), 2);
        let mode = cameras[0].modes[0];
        assert_eq!((mode.fps_numerator, mode.fps_denominator), (30000, 1001));
        assert_eq!(cameras[1].modes[0].fps(), 60);
    }
}
