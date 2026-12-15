//! Apple VideoToolbox hardware H.264 / HEVC Annex-B decoder -> zero-copy NV12 CVPixelBuffer.
use super::capture::CvPixelBuffer;
use crate::media::{ConnectionMediaProfile, VideoCodec};
use anyhow::{Context, Result, ensure};
use farwing_protocol::session::{Codec as SessionCodec, Decoder as SessionDecoder};
use std::ffi::c_void;
use std::ptr::NonNull;

unsafe extern "C" {
    fn fw_vt_decoder_create(codec_id: u32) -> *mut c_void;
    fn fw_vt_decoder_destroy(handle: *mut c_void);
    fn fw_vt_decoder_decode_annex_b(
        handle: *mut c_void,
        data: *const u8,
        len: usize,
        pts_100ns: i64,
        out_pixel_buffer: *mut *mut c_void,
        out_width: *mut u32,
        out_height: *mut u32,
        out_hardware: *mut bool,
    ) -> i32;
    #[cfg(test)]
    fn fw_cv_pixel_buffer_inspect(
        cv_pixel_buffer: *mut c_void,
        out_width: *mut u32,
        out_height: *mut u32,
        out_pixel_format: *mut u32,
        out_has_nonzero_luma: *mut bool,
    ) -> bool;
}

pub(crate) struct VideoToolboxDecoder {
    raw: NonNull<c_void>,
    #[allow(dead_code)]
    codec: VideoCodec,
    hardware: bool,
}

unsafe impl Send for VideoToolboxDecoder {}

impl VideoToolboxDecoder {
    pub(crate) fn new(codec: VideoCodec) -> Result<Self> {
        let codec_id = match codec {
            VideoCodec::H264 => 0,
            VideoCodec::H265 => 1,
            VideoCodec::Av1 => anyhow::bail!("VideoToolbox AV1 decoding is not enabled in Phase 2"),
        };
        let ptr = unsafe { fw_vt_decoder_create(codec_id) };
        let raw = NonNull::new(ptr).context("failed to allocate VideoToolbox decoder")?;
        Ok(Self {
            raw,
            codec,
            hardware: false,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub(crate) fn is_hardware(&self) -> bool {
        self.hardware
    }

    /// Decode an Annex-B H.264 / HEVC access unit into an IOSurface-backed NV12 `CvPixelBuffer`.
    pub(crate) fn decode_annex_b(
        &mut self,
        annex_b: &[u8],
        pts_100ns: i64,
    ) -> Result<Option<CvPixelBuffer>> {
        if annex_b.is_empty() {
            return Ok(None);
        }
        let mut pb_ptr: *mut c_void = std::ptr::null_mut();
        let mut width: u32 = 0;
        let mut height: u32 = 0;
        let mut hw: bool = self.hardware;
        let rc = unsafe {
            fw_vt_decoder_decode_annex_b(
                self.raw.as_ptr(),
                annex_b.as_ptr(),
                annex_b.len(),
                pts_100ns,
                &mut pb_ptr,
                &mut width,
                &mut height,
                &mut hw,
            )
        };
        self.hardware = hw;
        ensure!(rc == 0, "VideoToolbox decode failed (OSStatus={rc})");
        let Some(raw) = NonNull::new(pb_ptr) else {
            return Ok(None);
        };
        Ok(Some(CvPixelBuffer::from_retained(raw, width, height, pts_100ns)))
    }
}

impl Drop for VideoToolboxDecoder {
    fn drop(&mut self) {
        // SAFETY: owned pointer created by fw_vt_decoder_create.
        unsafe { fw_vt_decoder_destroy(self.raw.as_ptr()) };
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelBufferInfo {
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub has_nonzero_luma: bool,
}

#[cfg(test)]
pub(crate) fn inspect_pixel_buffer(buf: &CvPixelBuffer) -> Option<PixelBufferInfo> {
    let mut width = 0u32;
    let mut height = 0u32;
    let mut pixel_format = 0u32;
    let mut has_nonzero_luma = false;
    let ok = unsafe {
        fw_cv_pixel_buffer_inspect(
            buf.as_ptr(),
            &mut width,
            &mut height,
            &mut pixel_format,
            &mut has_nonzero_luma,
        )
    };
    ok.then_some(PixelBufferInfo {
        width,
        height,
        pixel_format,
        has_nonzero_luma,
    })
}

/// Advertise native Apple VideoToolbox hardware decoders during `session.start` negotiation.
///
/// `Negotiated::new` matches `(codec, chroma444, bit10)` strictly per entry, so each
/// supported HEVC profile (8-bit 4:2:0, 10-bit 4:2:0 HDR, 8-bit 4:4:4, 10-bit 4:4:4)
/// must be declared as its own `SessionDecoder`.
pub(crate) fn detect_macos_decoder_support(_profile: ConnectionMediaProfile) -> Vec<SessionDecoder> {
    let make = |codec: SessionCodec, chroma444: bool, bit10: bool| SessionDecoder {
        codec,
        chroma444,
        bit10,
        width: 3840,
        height: 2160,
        hardware: true,
        av1_visible_size: false,
    };
    vec![
        make(SessionCodec::Hevc, false, false),
        make(SessionCodec::Hevc, false, true),
        make(SessionCodec::Hevc, true, false),
        make(SessionCodec::Hevc, true, true),
        make(SessionCodec::H264, false, false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::encoding::Codec;
    use crate::platform::macos::encoder::VideoToolboxEncoder;

    fn pattern_bgra(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                buf[off] = ((x.wrapping_add(u32::from(seed)) * 3) & 0xff) as u8;
                buf[off + 1] = ((y.wrapping_add(u32::from(seed)) * 5) & 0xff) as u8;
                buf[off + 2] = (((x ^ y).wrapping_add(u32::from(seed))) & 0xff) as u8;
                buf[off + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn videotoolbox_roundtrip_h264_and_hevc_including_resolution_switch() {
        const NV12_FOURCC: u32 = u32::from_be_bytes(*b"420v");
        for (enc_codec, dec_codec) in [
            (Codec::H264, VideoCodec::H264),
            (Codec::H265, VideoCodec::H265),
        ] {
            let mut dec = VideoToolboxDecoder::new(dec_codec).expect("create VT decoder");

            // 1) Decode 1280x720 stream (keyframe + P-frame)
            let mut enc720 = VideoToolboxEncoder::new(1280, 720, enc_codec, 60, 4_000_000)
                .expect("create 720p VT encoder");
            let f0 = pattern_bgra(1280, 720, 10);
            let f1 = pattern_bgra(1280, 720, 20);
            let au0 = enc720
                .encode_bgra(&f0, 1280 * 4, 0, true)
                .expect("encode 720p IDR")
                .expect("720p IDR bytes");
            let pb0 = dec
                .decode_annex_b(&au0.data, 0)
                .expect("decode 720p IDR")
                .expect("720p decoded CVPixelBuffer");
            let info0 = inspect_pixel_buffer(&pb0).expect("inspect 720p pixel buffer");
            assert_eq!((info0.width, info0.height), (1280, 720));
            assert_eq!(info0.pixel_format, NV12_FOURCC);
            assert!(info0.has_nonzero_luma, "{dec_codec:?}: decoded luma should be non-zero");

            let au1 = enc720
                .encode_bgra(&f1, 1280 * 4, 166_667, false)
                .expect("encode 720p P")
                .expect("720p P bytes");
            let pb1 = dec
                .decode_annex_b(&au1.data, 166_667)
                .expect("decode 720p P")
                .expect("720p P decoded CVPixelBuffer");
            assert_eq!((pb1.width, pb1.height), (1280, 720));

            // 2) Mid-stream resolution switch to 1920x1080 on the SAME decoder instance
            let mut enc1080 = VideoToolboxEncoder::new(1920, 1080, enc_codec, 60, 8_000_000)
                .expect("create 1080p VT encoder");
            let f2 = pattern_bgra(1920, 1080, 30);
            let au2 = enc1080
                .encode_bgra(&f2, 1920 * 4, 333_334, true)
                .expect("encode 1080p IDR")
                .expect("1080p IDR bytes");
            let pb2 = dec
                .decode_annex_b(&au2.data, 333_334)
                .expect("decode 1080p IDR after resolution switch")
                .expect("1080p decoded CVPixelBuffer");
            let info2 = inspect_pixel_buffer(&pb2).expect("inspect 1080p pixel buffer");
            assert_eq!((info2.width, info2.height), (1920, 1080));
            assert_eq!(info2.pixel_format, NV12_FOURCC);
            assert!(info2.has_nonzero_luma);
        }
    }
}
