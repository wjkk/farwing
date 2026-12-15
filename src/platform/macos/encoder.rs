//! Apple VideoToolbox hardware H.264 / HEVC low-latency Annex-B encoder
//! and Farwing host `encoder` facade on macOS.
pub(crate) use crate::media::encoding::{Encoded, FrameControl, FrameTiming};
use crate::media::encoding::{Backend, Capability, Codec, Color, Format, LtrOutput, Rate};
use anyhow::{Context, Result, ensure};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

unsafe extern "C" {
    fn fw_vt_encoder_create(
        width: u32,
        height: u32,
        codec_id: u32,
        fps: u32,
        bitrate_bps: u32,
        out_hardware: *mut bool,
    ) -> *mut c_void;
    fn fw_vt_encoder_reconfigure(handle: *mut c_void, bitrate_bps: u32, fps: u32);
    fn fw_vt_encoder_encode_pixel_buffer(
        handle: *mut c_void,
        cv_pixel_buffer: *mut c_void,
        pts_100ns: i64,
        force_keyframe: bool,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
        out_keyframe: *mut bool,
    ) -> i32;
    fn fw_vt_encoder_encode_bgra(
        handle: *mut c_void,
        bgra: *const u8,
        stride: usize,
        width: u32,
        height: u32,
        pts_100ns: i64,
        force_keyframe: bool,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
        out_keyframe: *mut bool,
    ) -> i32;
    fn fw_vt_encoder_destroy(handle: *mut c_void);
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct SwitchCandidate(pub String);

pub(crate) struct Runtime;

impl Runtime {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self)
    }

    pub(crate) fn with_gpu_compatibility(_compatible: bool) -> Result<Self> {
        Ok(Self)
    }

    pub(crate) fn begin_gpu_work(&mut self, _compatible: bool) {}
}

pub(crate) struct VideoToolboxEncoder {
    raw: NonNull<c_void>,
    width: u32,
    height: u32,
    format: Format,
    hardware: bool,
    last_bitrate: u32,
    last_fps: u32,
}

// Single-owner handle: all FFI calls take `&mut self`.
unsafe impl Send for VideoToolboxEncoder {}

impl VideoToolboxEncoder {
    pub(crate) fn new(
        width: u32,
        height: u32,
        codec: Codec,
        fps: u32,
        bitrate_bps: u32,
    ) -> Result<Self> {
        let codec_id = match codec {
            Codec::H264 => 0,
            Codec::H265 => 1,
            Codec::Av1 => anyhow::bail!("VideoToolbox does not support AV1 encoding on this target"),
        };
        ensure!(
            width > 0 && height > 0 && width <= 16384 && height <= 16384,
            "invalid VideoToolbox dimensions {width}x{height}"
        );
        let fps = fps.clamp(1, 240);
        let bitrate_bps = bitrate_bps.clamp(200_000, 150_000_000);
        let mut hardware = false;
        let ptr = unsafe {
            fw_vt_encoder_create(width, height, codec_id, fps, bitrate_bps, &mut hardware)
        };
        let raw = NonNull::new(ptr).context("VTCompressionSession creation failed")?;
        Ok(Self {
            raw,
            width,
            height,
            format: Format {
                codec,
                chroma: 1,
                depth: 8,
            },
            hardware,
            last_bitrate: bitrate_bps,
            last_fps: fps,
        })
    }

    pub(crate) fn is_hardware(&self) -> bool {
        self.hardware
    }

    #[allow(dead_code)]
    pub(crate) fn backend(&self) -> Backend {
        Backend::VideoToolbox
    }

    pub(crate) fn reconfigure(&mut self, bitrate_bps: u32, fps: u32) {
        let bitrate_bps = bitrate_bps.clamp(200_000, 150_000_000);
        let fps = fps.clamp(1, 240);
        if bitrate_bps == self.last_bitrate && fps == self.last_fps {
            return;
        }
        self.last_bitrate = bitrate_bps;
        self.last_fps = fps;
        // SAFETY: self.raw is a valid FwVtEncoder handle.
        unsafe { fw_vt_encoder_reconfigure(self.raw.as_ptr(), bitrate_bps, fps) };
    }

    /// Zero-copy encode directly from a ScreenCaptureKit `CVPixelBuffer`.
    pub(crate) fn encode_pixel_buffer(
        &mut self,
        buffer: &super::capture::CvPixelBuffer,
        pts_100ns: i64,
        force_keyframe: bool,
    ) -> Result<Option<Encoded>> {
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len: usize = 0;
        let mut keyframe = false;
        let rc = unsafe {
            fw_vt_encoder_encode_pixel_buffer(
                self.raw.as_ptr(),
                buffer.as_ptr(),
                pts_100ns,
                force_keyframe,
                &mut out_ptr,
                &mut out_len,
                &mut keyframe,
            )
        };
        ensure!(rc == 0, "VideoToolbox encode_pixel_buffer failed (OSStatus={rc})");
        if out_ptr.is_null() || out_len == 0 {
            return Ok(None);
        }
        let data = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        Ok(Some(Encoded {
            data,
            keyframe,
            timestamp_100ns: pts_100ns,
            is_new: true,
            timing: None,
            format: self.format,
            color: Color::Sdr.space(None),
            meta: None,
            ltr: LtrOutput::default(),
        }))
    }

    /// Encode a top-down 32-bit BGRA frame buffer into Annex-B H.264/HEVC.
    pub(crate) fn encode_bgra(
        &mut self,
        bgra: &[u8],
        stride: usize,
        pts_100ns: i64,
        force_keyframe: bool,
    ) -> Result<Option<Encoded>> {
        ensure!(
            stride >= (self.width as usize) * 4 && bgra.len() >= stride * (self.height as usize),
            "BGRA buffer too small for {}x{} (stride={stride}, len={})",
            self.width,
            self.height,
            bgra.len()
        );
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len: usize = 0;
        let mut keyframe = false;
        let rc = unsafe {
            fw_vt_encoder_encode_bgra(
                self.raw.as_ptr(),
                bgra.as_ptr(),
                stride,
                self.width,
                self.height,
                pts_100ns,
                force_keyframe,
                &mut out_ptr,
                &mut out_len,
                &mut keyframe,
            )
        };
        ensure!(rc == 0, "VideoToolbox encode_bgra failed (OSStatus={rc})");
        if out_ptr.is_null() || out_len == 0 {
            return Ok(None);
        }
        let data = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        Ok(Some(Encoded {
            data,
            keyframe,
            timestamp_100ns: pts_100ns,
            is_new: true,
            timing: None,
            format: self.format,
            color: Color::Sdr.space(None),
            meta: None,
            ltr: LtrOutput::default(),
        }))
    }
}

impl Drop for VideoToolboxEncoder {
    fn drop(&mut self) {
        // SAFETY: owned pointer created by fw_vt_encoder_create.
        unsafe { fw_vt_encoder_destroy(self.raw.as_ptr()) };
    }
}

// ---- Farwing Host Encoder Facade ----

pub(crate) struct Encoder {
    inner: VideoToolboxEncoder,
    is_software: bool,
}

impl Encoder {
    pub(crate) fn hardware_format(
        _device: &super::capture::Device,
        size: (u32, u32),
        format: Format,
        rate: Rate,
        _color: Color,
    ) -> Result<Self> {
        ensure!(
            format.chroma == 1 && format.depth == 8,
            "macOS VideoToolbox Phase 1B supports 8-bit 4:2:0 only (got {format:?})"
        );
        let inner = VideoToolboxEncoder::new(size.0, size.1, format.codec, rate.fps, rate.target)?;
        Ok(Self {
            inner,
            is_software: false,
        })
    }

    pub(crate) fn software_format(
        _device: &super::capture::Device,
        size: (u32, u32),
        format: Format,
        rate: Rate,
    ) -> Result<Self> {
        ensure!(
            format.chroma == 1 && format.depth == 8,
            "macOS VideoToolbox software fallback supports 8-bit 4:2:0 only"
        );
        let inner = VideoToolboxEncoder::new(size.0, size.1, format.codec, rate.fps, rate.target)?;
        Ok(Self {
            inner,
            is_software: true,
        })
    }

    pub(crate) fn reconfigure_stream(
        &mut self,
        _device: &super::capture::Device,
        _size: (u32, u32),
        _format: Format,
        _rate: Rate,
        _color: Color,
    ) -> Result<bool> {
        // Rebuild VTCompressionSession cleanly on resolution/color change.
        Ok(false)
    }

    pub(crate) fn implementation(&self) -> i32 {
        if self.is_software { 5 } else { 3 }
    }

    pub(crate) fn maximum_size(&self) -> (u32, u32) {
        match self.inner.format.codec {
            Codec::H265 => (7680, 4320),
            Codec::H264 => (4096, 2304),
            Codec::Av1 => (3840, 2160),
        }
    }

    pub(crate) fn configure_rate(&mut self, rate: Rate) -> Result<bool> {
        self.inner.reconfigure(rate.target, rate.fps);
        Ok(false)
    }

    pub(crate) fn ltr_slots(&self) -> u8 {
        0
    }

    pub(crate) fn encode_with(
        &mut self,
        texture: &super::capture::CvPixelBuffer,
        timestamp: i64,
        control: FrameControl,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Encoded>> {
        ensure!(
            !cancel.load(Ordering::Acquire),
            "{}",
            crate::i18n::t().system.encode_cancelled
        );
        let keyframe = control.keyframe || control.use_ltr.is_some();
        Ok(self
            .inner
            .encode_pixel_buffer(texture, timestamp, keyframe)?
            .into_iter()
            .collect())
    }
}

/// Probe Apple VideoToolbox H.264 & HEVC capabilities by encoding a real 1280x720 sample
/// and validating its Annex-B sequence header with [`crate::media::video_format::parse_stream_format`].
pub(crate) fn probe(
    _source: &mut dyn super::source::FrameSource,
    is_active: impl Fn() -> bool,
) -> Result<Vec<Capability>> {
    let (w, h) = (1280u32, 720u32);
    let stride = (w * 4) as usize;
    let mut sample = vec![0u8; stride * (h as usize)];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            sample[off] = (x & 0xff) as u8;
            sample[off + 1] = (y & 0xff) as u8;
            sample[off + 2] = ((x ^ y) & 0xff) as u8;
            sample[off + 3] = 255;
        }
    }

    let mut capabilities = Vec::new();
    for (codec, max_size) in [
        (Codec::H265, (7680, 4320)),
        (Codec::H264, (4096, 2304)),
    ] {
        ensure!(is_active(), "{}", crate::i18n::t().system.encode_preparation_cancelled);
        let format = Format {
            codec,
            chroma: 1,
            depth: 8,
        };
        let Ok(mut enc) = VideoToolboxEncoder::new(w, h, codec, 60, 4_000_000) else {
            continue;
        };
        let Ok(Some(encoded)) = enc.encode_bgra(&sample, stride, 0, true) else {
            continue;
        };
        let Some(parsed) =
            crate::media::video_format::parse_stream_format(codec.media(), &encoded.data)
        else {
            continue;
        };
        if parsed.chroma_format_idc == 1
            && parsed.bit_depth_luma == 8
            && parsed.bit_depth_chroma == 8
            && (parsed.visible_width, parsed.visible_height) == (w, h)
        {
            capabilities.push(Capability {
                adapter: 1,
                backend: if enc.is_hardware() {
                    Backend::VideoToolbox
                } else {
                    Backend::Software
                },
                format,
                maximum: max_size,
            });
        }
    }
    ensure!(
        !capabilities.is_empty(),
        "no working Apple VideoToolbox encoder found"
    );
    Ok(capabilities)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_bgra(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                buf[off] = ((x as u8).wrapping_add(seed)).wrapping_mul(3);
                buf[off + 1] = ((y as u8).wrapping_add(seed)).wrapping_mul(5);
                buf[off + 2] = ((x ^ y) as u8).wrapping_add(seed);
                buf[off + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn videotoolbox_encodes_valid_h264_and_hevc_annex_b() {
        let (w, h) = (1280, 720);
        let stride = (w * 4) as usize;
        let frame0 = synthetic_bgra(w, h, 1);
        let frame1 = synthetic_bgra(w, h, 2);
        let frame2 = synthetic_bgra(w, h, 3);

        for codec in [Codec::H264, Codec::H265] {
            let mut enc = VideoToolboxEncoder::new(w, h, codec, 60, 4_000_000)
                .expect("VideoToolbox encoder creation should succeed");
            assert_eq!(enc.backend(), Backend::VideoToolbox);

            let out0 = enc
                .encode_bgra(&frame0, stride, 0, true)
                .expect("encode frame 0")
                .expect("frame 0 output");
            assert!(out0.keyframe, "{codec:?}: first frame must be keyframe");
            let parsed = crate::media::video_format::parse_stream_format(codec.media(), &out0.data)
                .expect("Annex-B stream format must parse cleanly");
            assert_eq!((parsed.visible_width, parsed.visible_height), (w, h));
            assert_eq!(parsed.bit_depth_luma, 8);
            assert_eq!(parsed.chroma_format_idc, 1);

            enc.reconfigure(2_500_000, 30);
            let out1 = enc
                .encode_bgra(&frame1, stride, 166_667, false)
                .expect("encode frame 1")
                .expect("frame 1 output");
            assert!(!out1.data.is_empty());

            let out2 = enc
                .encode_bgra(&frame2, stride, 333_334, true)
                .expect("encode forced keyframe")
                .expect("frame 2 output");
            assert!(out2.keyframe, "{codec:?}: forced keyframe flag must be honored");
        }
    }
}
