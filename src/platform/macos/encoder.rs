//! Apple VideoToolbox hardware H.264 / HEVC low-latency Annex-B encoder.
use crate::media::encoding::{Backend, Codec, Color, Encoded, Format, LtrOutput};
use anyhow::{Context, Result, ensure};
use std::ffi::c_void;
use std::ptr::NonNull;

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

pub(crate) struct VideoToolboxEncoder {
    raw: NonNull<c_void>,
    width: u32,
    height: u32,
    format: Format,
    hardware: bool,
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
        })
    }

    pub(crate) fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub(crate) fn backend(&self) -> Backend {
        Backend::VideoToolbox
    }

    pub(crate) fn reconfigure(&mut self, bitrate_bps: u32, fps: u32) {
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
