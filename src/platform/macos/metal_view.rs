//! Native Metal presenter (`CAMetalLayer` + `CVMetalTextureCache` zero-copy NV12 + `egui` HUD).
use super::capture::CvPixelBuffer;
use anyhow::{Context, Result};
use std::ffi::c_void;
use std::ptr::NonNull;

#[repr(C)]
#[derive(Clone, Copy)]
struct FwEguiVertexC {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

#[repr(C)]
struct FwEguiMeshC {
    texture_id: u64,
    clip_x: u32,
    clip_y: u32,
    clip_w: u32,
    clip_h: u32,
    vertices: *const FwEguiVertexC,
    vertex_count: usize,
    indices: *const u32,
    index_count: usize,
}

unsafe extern "C" {
    fn fw_metal_view_create(
        ns_view_ptr: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> *mut c_void;
    fn fw_metal_view_destroy(handle: *mut c_void);
    fn fw_metal_view_resize(handle: *mut c_void, width_px: u32, height_px: u32, scale: f32);
    fn fw_metal_view_texture_set(
        handle: *mut c_void,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba_ptr: *const u8,
        is_partial: bool,
        x: u32,
        y: u32,
    );
    fn fw_metal_view_texture_free(handle: *mut c_void, tex_id: u64);
    fn fw_metal_view_render(
        handle: *mut c_void,
        cv_pixel_buffer_or_null: *mut c_void,
        video_rect_ndc: *const f32,
        meshes: *const FwEguiMeshC,
        mesh_count: usize,
    ) -> bool;
}

fn texture_id_to_u64(id: egui::TextureId) -> u64 {
    match id {
        egui::TextureId::Managed(n) => n,
        egui::TextureId::User(n) => (1u64 << 63) | n,
    }
}

pub(crate) struct MetalPresenter {
    raw: NonNull<c_void>,
    width_px: u32,
    height_px: u32,
    scale: f32,
}

impl MetalPresenter {
    /// Attach a `CAMetalLayer` to a macOS `NSView` pointer from `winit` (`RawWindowHandle::AppKit`).
    pub(crate) unsafe fn new(
        ns_view: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self> {
        let ptr = unsafe { fw_metal_view_create(ns_view, width_px, height_px, scale) };
        let raw = NonNull::new(ptr).context("failed to initialize macOS Metal presenter")?;
        Ok(Self {
            raw,
            width_px: width_px.max(1),
            height_px: height_px.max(1),
            scale: if scale > 0.0 { scale } else { 1.0 },
        })
    }

    pub(crate) fn resize(&mut self, width_px: u32, height_px: u32, scale: f32) {
        self.width_px = width_px.max(1);
        self.height_px = height_px.max(1);
        self.scale = if scale > 0.0 { scale } else { 1.0 };
        unsafe {
            fw_metal_view_resize(self.raw.as_ptr(), self.width_px, self.height_px, self.scale);
        }
    }

    pub(crate) fn apply_textures_delta(&mut self, delta: &egui::TexturesDelta) {
        for (id, image_deltas) in &delta.set {
            let tid = texture_id_to_u64(*id);
            for image_delta in image_deltas {
                let (width, height, rgba): (u32, u32, Vec<u8>) = match &image_delta.image {
                    egui::ImageData::Color(img) => {
                        let bytes: Vec<u8> = img
                            .pixels
                            .iter()
                            .flat_map(|c| c.to_array())
                            .collect();
                        (img.size[0] as u32, img.size[1] as u32, bytes)
                    }
                };
                let (is_partial, x, y) = match image_delta.pos {
                    Some([px, py]) => (true, px as u32, py as u32),
                    None => (false, 0, 0),
                };
                unsafe {
                    fw_metal_view_texture_set(
                        self.raw.as_ptr(),
                        tid,
                        width,
                        height,
                        rgba.as_ptr(),
                        is_partial,
                        x,
                        y,
                    );
                }
            }
        }
    }

    pub(crate) fn free_textures<'a>(&mut self, ids: impl IntoIterator<Item = &'a egui::TextureId>) {
        for id in ids {
            unsafe { fw_metal_view_texture_free(self.raw.as_ptr(), texture_id_to_u64(*id)) };
        }
    }

    /// Compute aspect-preserving letterbox rect inside `[0..win_w, top_inset_px..win_h]`
    /// in both normalized window coordinates `[0,1]` (for mouse mapping) and Metal NDC `[-1, 1]`.
    pub(crate) fn video_rect(
        &self,
        video_w: u32,
        video_h: u32,
        top_inset_px: f32,
    ) -> ([f32; 4], [f32; 4]) {
        compute_video_rect(self.width_px, self.height_px, video_w, video_h, top_inset_px)
    }

    pub(crate) fn render(
        &mut self,
        frame: Option<&CvPixelBuffer>,
        primitives: &[egui::ClippedPrimitive],
        top_inset_px: f32,
    ) -> [f32; 4] {
        let (norm_rect, ndc_rect) = if let Some(pb) = frame {
            self.video_rect(pb.width, pb.height, top_inset_px)
        } else {
            ([0.0, 0.0, 1.0, 1.0], [-1.0, -1.0, 1.0, 1.0])
        };

        let mut vertex_storage: Vec<Vec<FwEguiVertexC>> = Vec::with_capacity(primitives.len());
        let mut index_storage: Vec<Vec<u32>> = Vec::with_capacity(primitives.len());
        let mut meshes: Vec<FwEguiMeshC> = Vec::with_capacity(primitives.len());

        for prim in primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                continue;
            };
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            let min_x = (prim.clip_rect.min.x * self.scale).floor().max(0.0) as u32;
            let min_y = (prim.clip_rect.min.y * self.scale).floor().max(0.0) as u32;
            let max_x = (prim.clip_rect.max.x * self.scale).ceil().max(0.0) as u32;
            let max_y = (prim.clip_rect.max.y * self.scale).ceil().max(0.0) as u32;
            if max_x <= min_x || max_y <= min_y {
                continue;
            }
            let verts: Vec<FwEguiVertexC> = mesh
                .vertices
                .iter()
                .map(|v| {
                    let [r, g, b, a] = v.color.to_array();
                    FwEguiVertexC {
                        x: v.pos.x,
                        y: v.pos.y,
                        u: v.uv.x,
                        v: v.uv.y,
                        r,
                        g,
                        b,
                        a,
                    }
                })
                .collect();
            let idxs = mesh.indices.clone();
            vertex_storage.push(verts);
            index_storage.push(idxs);
            let vref = vertex_storage.last().unwrap();
            let iref = index_storage.last().unwrap();
            meshes.push(FwEguiMeshC {
                texture_id: texture_id_to_u64(mesh.texture_id),
                clip_x: min_x,
                clip_y: min_y,
                clip_w: max_x - min_x,
                clip_h: max_y - min_y,
                vertices: vref.as_ptr(),
                vertex_count: vref.len(),
                indices: iref.as_ptr(),
                index_count: iref.len(),
            });
        }

        let pb_ptr = frame.map_or(std::ptr::null_mut(), CvPixelBuffer::as_ptr);
        unsafe {
            fw_metal_view_render(
                self.raw.as_ptr(),
                pb_ptr,
                ndc_rect.as_ptr(),
                meshes.as_ptr(),
                meshes.len(),
            );
        }
        norm_rect
    }
}

impl Drop for MetalPresenter {
    fn drop(&mut self) {
        unsafe { fw_metal_view_destroy(self.raw.as_ptr()) };
    }
}

/// Pure aspect-fit letterbox calculation below `top_inset_px` (HUD / drawer height).
pub(crate) fn compute_video_rect(
    win_width_px: u32,
    win_height_px: u32,
    video_w: u32,
    video_h: u32,
    top_inset_px: f32,
) -> ([f32; 4], [f32; 4]) {
    let win_w = win_width_px.max(1) as f32;
    let win_h = win_height_px.max(1) as f32;
    let top = top_inset_px.clamp(0.0, (win_h - 1.0).max(0.0));
    let avail_h = (win_h - top).max(1.0);
    let vw = video_w.max(1) as f32;
    let vh = video_h.max(1) as f32;
    let scale = (win_w / vw).min(avail_h / vh);
    let draw_w = vw * scale;
    let draw_h = vh * scale;
    let x0 = (win_w - draw_w) * 0.5;
    let y0 = top + (avail_h - draw_h) * 0.5;
    // Normalized [left, top, right, bottom] in [0, 1]
    let norm = [
        x0 / win_w,
        y0 / win_h,
        (x0 + draw_w) / win_w,
        (y0 + draw_h) / win_h,
    ];
    // NDC [left, bottom, right, top] in [-1, 1]
    let ndc = [
        norm[0] * 2.0 - 1.0,
        1.0 - norm[3] * 2.0,
        norm[2] * 2.0 - 1.0,
        1.0 - norm[1] * 2.0,
    ];
    (norm, ndc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_rect_respects_top_inset_and_letterbox_math() {
        // 16:9 video in 16:9 window without HUD inset -> fills full window.
        let (norm, ndc) = compute_video_rect(1920, 1080, 1920, 1080, 0.0);
        assert!((norm[0] - 0.0).abs() < 1e-6 && (norm[2] - 1.0).abs() < 1e-6);
        assert!((norm[1] - 0.0).abs() < 1e-6 && (norm[3] - 1.0).abs() < 1e-6);
        assert!((ndc[0] - (-1.0)).abs() < 1e-6 && (ndc[2] - 1.0).abs() < 1e-6);
        assert!((ndc[1] - (-1.0)).abs() < 1e-6 && (ndc[3] - 1.0).abs() < 1e-6);

        // 4:3 (1024x768) video in 2560x1520 Retina window with 68px HUD bar -> strictly below HUD.
        let (norm_hud, ndc_hud) = compute_video_rect(2560, 1520, 1024, 768, 68.0);
        let hud_top_norm = 68.0 / 1520.0;
        assert!(
            norm_hud[1] >= hud_top_norm - 1e-6,
            "video top {} must not overlap HUD {}",
            norm_hud[1],
            hud_top_norm
        );
        assert!((norm_hud[3] - 1.0).abs() < 1e-5, "pillarboxed 4:3 should reach bottom edge");
        let draw_w = (norm_hud[2] - norm_hud[0]) * 2560.0;
        let draw_h = (norm_hud[3] - norm_hud[1]) * 1520.0;
        assert!(((draw_w / draw_h) - (4.0 / 3.0)).abs() < 1e-4, "aspect ratio preserved");
        assert!((ndc_hud[3] - (1.0 - norm_hud[1] * 2.0)).abs() < 1e-5);

        // HUD + unlock drawer expanded (148px): video shifts cleanly below drawer.
        let (norm_drawer, _) = compute_video_rect(2560, 1520, 1024, 768, 148.0);
        assert!(norm_drawer[1] >= 148.0 / 1520.0 - 1e-6);
        assert!(norm_drawer[1] > norm_hud[1]);
    }
}
