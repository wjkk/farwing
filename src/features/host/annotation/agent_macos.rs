//! Session-owned annotation snapshots. Only the main queue touches the windows.
use super::{Context, Outcome, Refusal, model::Model};
use crate::platform::display::cg_display_id;
use crate::protocol::annotation::Op;
use anyhow::{Context as _, Result};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use tokio_util::sync::CancellationToken;

#[repr(C)]
struct Line {
    color: u32,
    width: f32,
    count: usize,
}

struct Scene {
    board: u32,
    lines: Vec<Line>,
    points: Vec<[f32; 2]>,
}

impl Scene {
    fn snapshot(model: &Model, screen: i32) -> Self {
        let mut scene = Self {
            // Board colors are always opaque, so zero represents no board.
            board: model.boards.get(&screen).copied().unwrap_or(0),
            lines: Vec::new(),
            points: Vec::new(),
        };
        for (_, stroke) in model.strokes.range((screen, 0)..=(screen, u32::MAX)) {
            scene.lines.push(Line {
                color: stroke.color,
                width: stroke.width,
                count: stroke.points.len(),
            });
            scene
                .points
                .extend(stroke.points.iter().map(|p| [p.x, p.y]));
        }
        scene
    }
}

unsafe extern "C" {
    fn fw_macos_overlay_create() -> *mut c_void;
    fn fw_macos_overlay_update(
        handle: *mut c_void,
        display: u32,
        board: u32,
        lines: *const Line,
        line_count: usize,
        points: *const [f32; 2],
        point_count: usize,
    );
    fn fw_macos_overlay_destroy(handle: *mut c_void);
}

struct Overlay(NonNull<c_void>);

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe { fw_macos_overlay_destroy(self.0.as_ptr()) };
    }
}

#[derive(Default)]
pub(super) struct Backend {
    context: Context,
    model: Model,
    overlays: BTreeMap<u32, Overlay>,
}

impl Backend {
    pub fn exchange(
        &mut self,
        context: Context,
        ops: &[&Op],
        cancel: &CancellationToken,
    ) -> Result<Vec<Outcome>> {
        if !context.allowed || cancel.is_cancelled() {
            *self = Self::default();
            return Ok(vec![Err(Refusal::NotAllowed); ops.len().max(1)]);
        }
        let outcomes = self.apply(context, ops);
        if !self.model.enabled {
            self.overlays.clear();
            return Ok(outcomes);
        }
        let mut dirty = std::mem::take(&mut self.model.dirty);
        dirty.extend(
            std::mem::take(&mut self.model.appended)
                .into_iter()
                .map(|(id, _)| id),
        );
        if dirty.is_empty() {
            return Ok(outcomes);
        }
        self.overlays.retain(|id, _| {
            self.context
                .screens
                .iter()
                .any(|screen| cg_display_id(screen) == Some(*id))
        });
        for screen in &self.context.screens {
            if !dirty.contains(&screen.id) {
                continue;
            }
            let display = cg_display_id(screen).context("invalid annotation display")?;
            let scene = Scene::snapshot(&self.model, screen.id);
            if scene.board == 0 && scene.lines.is_empty() {
                self.overlays.remove(&display);
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = self.overlays.entry(display)
            {
                let raw = unsafe { fw_macos_overlay_create() };
                entry.insert(Overlay(
                    NonNull::new(raw).context("could not create overlay")?,
                ));
            }
            // The bridge copies both slices before enqueueing the main-thread update.
            unsafe {
                fw_macos_overlay_update(
                    self.overlays[&display].0.as_ptr(),
                    display,
                    scene.board,
                    scene.lines.as_ptr(),
                    scene.lines.len(),
                    scene.points.as_ptr(),
                    scene.points.len(),
                );
            }
        }
        Ok(outcomes)
    }

    fn apply(&mut self, context: Context, ops: &[&Op]) -> Vec<Outcome> {
        self.model.reconcile(&self.context, &context);
        self.context = context;
        ops.iter()
            .map(|op| self.model.apply(&self.context, op, Ok(())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::capture::Screen;
    use crate::protocol::annotation::{Board, Point, Stroke, StrokeId, Strokes};

    fn context() -> Context {
        Context {
            allowed: true,
            current: 7,
            screens: vec![Screen {
                id: 7,
                device_name: "cg:99".into(),
                display_name: "Test".into(),
                width: 200,
                height: 100,
                left: 0,
                top: 0,
                primary: true,
                fps: 60,
                dpi_scale: Some(100),
                hdr: false,
                adapter: 1,
                render_adapter: None,
                identity: None,
            }],
        }
    }

    #[test]
    fn applies_edits_and_serializes_normalized_scene_per_screen() {
        let mut backend = Backend::default();
        let stroke = Stroke {
            id: 1,
            screen: 7,
            color: 0x80123456,
            width: 3.5,
            points: vec![Point { x: 0.25, y: 0.75 }],
        };
        let draw = Op::Draw(stroke.clone());
        let board = Op::Board(Board {
            screen: 7,
            color: Some(0xffabcdef),
        });
        let ops = [
            &draw,
            &Op::Show(true),
            &board,
            &draw,
            &draw,
            &Op::Put(Stroke::default()),
        ];
        assert_eq!(
            backend.apply(context(), &ops),
            [
                Err(Refusal::Off),
                Ok(()),
                Ok(()),
                Ok(()),
                Ok(()),
                Err(Refusal::Invalid),
            ]
        );
        let scene = Scene::snapshot(&backend.model, 7);
        assert_eq!(scene.board, 0xffabcdef);
        assert_eq!(scene.lines.len(), 1);
        assert_eq!(scene.lines[0].count, 2);
        assert_eq!(scene.lines[0].color, stroke.color);
        assert_eq!(scene.lines[0].width, stroke.width);
        assert_eq!(scene.points, [[0.25, 0.75]; 2]);
        assert!(Scene::snapshot(&backend.model, 8).lines.is_empty());
        let erase = Op::Erase(StrokeId { screen: 7, id: 1 });
        assert_eq!(backend.apply(context(), &[&erase]), [Ok(())]);
        assert!(backend.model.strokes.is_empty());
        let restore = Op::Restore(Strokes {
            strokes: vec![stroke],
        });
        assert_eq!(
            backend.apply(context(), &[&restore, &Op::Clear(false)]),
            [Ok(()); 2]
        );
        assert!(backend.model.strokes.is_empty());
        assert_eq!(backend.model.boards.len(), 1);
        assert_eq!(backend.apply(context(), &[&Op::Show(false)]), [Ok(())]);
        assert!(!backend.model.enabled && backend.model.boards.is_empty());
    }

    #[test]
    fn revocation_and_cancellation_clear_and_refuse() {
        let mut backend = Backend::default();
        let cancel = CancellationToken::new();
        let show = Op::Show(true);
        assert_eq!(
            backend.exchange(context(), &[&show], &cancel).unwrap(),
            [Ok(())]
        );
        let denied = Context {
            allowed: false,
            ..context()
        };
        assert_eq!(
            backend.exchange(denied, &[&show, &show], &cancel).unwrap(),
            [Err(Refusal::NotAllowed); 2]
        );
        assert!(!backend.model.enabled);
        cancel.cancel();
        assert_eq!(
            backend.exchange(context(), &[&show], &cancel).unwrap(),
            [Err(Refusal::NotAllowed)]
        );
    }
}
