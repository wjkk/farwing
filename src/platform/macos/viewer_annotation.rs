//! Annotation tools use logical canvas coordinates. Only the wire representation is normalized.
use super::tr;
use crate::features::stream_control::{
    StreamControlHandle,
    annotation::{Point, Stroke, Style},
};
use anyhow::Result;
use egui::{Color32, Pos2, Rect, pos2, vec2};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pen,
    Line,
    Rect,
    Ellipse,
    Arrow,
    Eraser,
}

#[derive(Clone, Copy)]
pub(super) struct Tools {
    tool: Tool,
    style: Style,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            tool: Tool::Pen,
            style: Style {
                width: 4.0,
                ..Style::default()
            },
        }
    }
}

fn color(argb: u32) -> Color32 {
    let [a, r, g, b] = argb.to_be_bytes();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

impl Tools {
    pub(super) fn drawer(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        owner: u64,
        screen: i32,
    ) -> Result<()> {
        let snap = sc.annotation_snapshot();
        let mut enabled = snap.enabled;
        ui.horizontal_wrapped(|ui| -> Result<()> {
            if ui
                .add_enabled(
                    !snap.toggling,
                    egui::Checkbox::new(&mut enabled, tr("启用批注", "Enable annotation")),
                )
                .changed()
            {
                sc.annotation_toggle(!snap.enabled)?;
            }
            for (tool, label) in [
                (Tool::Pen, tr("画笔", "Pen")),
                (Tool::Line, tr("直线", "Line")),
                (Tool::Rect, tr("矩形", "Rect")),
                (Tool::Ellipse, tr("椭圆", "Ellipse")),
                (Tool::Arrow, tr("箭头", "Arrow")),
                (Tool::Eraser, tr("橡皮擦", "Eraser")),
            ] {
                ui.selectable_value(&mut self.tool, tool, label);
            }
            for argb in [
                0xffff4444, 0xffffb830, 0xff3dd68c, 0xff38bdf8, 0xff5b8cff, 0xffffffff, 0xff111827,
            ] {
                let mut button = egui::Button::new("")
                    .fill(color(argb))
                    .min_size(vec2(20., 20.));
                if argb == self.style.argb {
                    button = button.stroke((2., ui.visuals().selection.stroke.color));
                }
                if ui.add(button).clicked() {
                    self.style.argb = argb;
                }
            }
            for width in [2., 4., 8.] {
                ui.selectable_value(&mut self.style.width, width, format!("{width} px"));
            }
            Ok(())
        })
        .inner?;
        ui.horizontal_wrapped(|ui| -> Result<()> {
            if ui
                .add_enabled(snap.can_undo, egui::Button::new(tr("撤销", "Undo")))
                .clicked()
            {
                sc.annotation_undo()?;
            }
            if ui
                .add_enabled(snap.can_redo, egui::Button::new(tr("重做", "Redo")))
                .clicked()
            {
                sc.annotation_redo()?;
            }
            if ui
                .add_enabled(
                    !snap.busy && (snap.enabled || snap.uncertain),
                    egui::Button::new(tr("清空", "Clear")),
                )
                .clicked()
            {
                sc.annotation_clear()?;
            }
            ui.label(tr("白板", "Whiteboard"));
            let current = sc.annotation_board_color(screen);
            for (rgb, label) in [
                (None, tr("关闭", "Off")),
                (Some([0x18, 0x1c, 0x24]), tr("深色", "Dark")),
                (Some([0xf8, 0xfa, 0xfc]), tr("白色", "White")),
                (Some([0x16, 0x30, 0x24]), tr("黑板", "Chalkboard")),
            ] {
                if ui
                    .add_enabled(
                        snap.enabled && !snap.busy && !snap.board_busy,
                        egui::Button::selectable(current == rgb, label),
                    )
                    .clicked()
                    && current != rgb
                {
                    sc.annotation_board(owner, screen, rgb)?;
                }
            }
            let mut share = sc.share_pointer();
            if ui
                .checkbox(&mut share, tr("共享指针", "Share pointer"))
                .changed()
            {
                sc.set_share_pointer(share);
            }
            Ok(())
        })
        .inner
    }
}

fn build_line_points(start: Pos2, end: Pos2) -> Vec<Pos2> {
    vec![start, end]
}

fn build_rect_points(start: Pos2, end: Pos2) -> Vec<Pos2> {
    vec![
        start,
        pos2(end.x, start.y),
        end,
        pos2(start.x, end.y),
        start,
    ]
}

fn build_ellipse_points(start: Pos2, end: Pos2) -> Vec<Pos2> {
    let bounds = Rect::from_two_pos(start, end);
    let mut points = Vec::with_capacity(65);
    for i in 0..64 {
        let (sin, cos) = (std::f32::consts::TAU * i as f32 / 64.).sin_cos();
        points.push(bounds.center() + bounds.size() * vec2(cos, sin) * 0.5);
    }
    points.push(points[0]);
    points
}

fn build_arrow_points(start: Pos2, end: Pos2) -> Vec<Pos2> {
    let delta = end - start;
    let head = delta.normalized() * (delta.length() * 0.35).min(20.);
    let wing = vec2(-head.y, head.x) * 0.5;
    vec![start, end, end - head + wing, end, end - head - wing]
}

fn normalize(rect: Rect, pos: Pos2) -> Point {
    let xy = (pos - rect.min) / rect.size();
    Point {
        x: xy.x.clamp(0., 1.),
        y: xy.y.clamp(0., 1.),
    }
}

fn project(rect: Rect, p: Point) -> Pos2 {
    rect.min + rect.size() * vec2(p.x, p.y)
}

// Distance in logical points, so the eraser works equally on wide and tall displays.
fn hit_test_stroke(stroke: &Stroke, rect: Rect, pos: Pos2, scale: f32) -> Option<f32> {
    let mut points = stroke.points.iter().map(|p| project(rect, *p));
    let mut a = points.next()?;
    let mut distance = a.distance(pos);
    for b in points {
        let ab = b - a;
        let t = ((pos - a).dot(ab) / ab.length_sq().max(f32::EPSILON)).clamp(0., 1.);
        distance = distance.min(pos.distance(a + ab * t));
        a = b;
    }
    (distance <= 5. + stroke.style.width * scale * 0.5).then_some(distance)
}

pub(super) struct Gesture {
    tool: Tool,
    screen: i32,
    start: Pos2,
    rect: Rect,
}

impl Gesture {
    pub(super) fn begin(
        sc: &StreamControlHandle,
        owner: u64,
        screen: i32,
        tools: Tools,
        rect: Rect,
        start: Pos2,
    ) -> Result<Self> {
        let gesture = Self {
            tool: tools.tool,
            screen,
            start,
            rect,
        };
        let point = normalize(rect, start);
        match tools.tool {
            Tool::Pen => sc.annotation_begin(owner, screen, vec![point], tools.style)?,
            Tool::Eraser => gesture.erase(sc, start)?,
            _ => sc.annotation_shape_begin(owner, screen, vec![point], tools.style)?,
        }
        Ok(gesture)
    }

    fn erase(&self, sc: &StreamControlHandle, pos: Pos2) -> Result<()> {
        if sc.annotation_snapshot().busy {
            return Ok(());
        }
        let scale = sc.annotation_line_scale(self.screen, self.rect.width());
        let nearest = sc
            .annotation_strokes(self.screen)
            .iter()
            .rev()
            .filter_map(|s| hit_test_stroke(s, self.rect, pos, scale).map(|d| (d, s.id)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, id)) = nearest {
            sc.annotation_erase(id)?;
        }
        Ok(())
    }

    pub(super) fn matches(&self, screen: i32, rect: Rect) -> bool {
        self.screen == screen && self.rect == rect
    }

    pub(super) fn update(&self, sc: &StreamControlHandle, owner: u64, pos: Pos2) -> Result<()> {
        let points = match self.tool {
            Tool::Pen => {
                sc.annotation_append(owner, normalize(self.rect, pos));
                return Ok(());
            }
            Tool::Eraser => return self.erase(sc, pos),
            Tool::Line => build_line_points(self.start, pos),
            Tool::Rect => build_rect_points(self.start, pos),
            Tool::Ellipse => build_ellipse_points(self.start, pos),
            Tool::Arrow => build_arrow_points(self.start, pos),
        };
        sc.annotation_shape_update(
            owner,
            points
                .into_iter()
                .map(|p| normalize(self.rect, p))
                .collect(),
        )
    }

    pub(super) fn finish(self, sc: &StreamControlHandle, owner: u64, commit: bool) {
        match self.tool {
            Tool::Pen => sc.annotation_finish(owner),
            Tool::Eraser => {}
            _ => sc.annotation_shape_end(owner, commit),
        }
    }
}

pub(super) fn paint(ui: &egui::Ui, sc: &StreamControlHandle, screen: i32, rect: Rect) {
    let painter = ui.painter().with_clip_rect(rect);
    if let Some([r, g, b]) = sc.annotation_board_color(screen) {
        painter.rect_filled(rect, 0., Color32::from_rgb(r, g, b));
    }
    let scale = sc.annotation_line_scale(screen, rect.width());
    for stroke in sc.annotation_strokes(screen) {
        let width = stroke.style.width * scale;
        let ink = color(stroke.style.argb);
        let points: Vec<_> = stroke
            .points
            .into_iter()
            .map(|p| project(rect, p))
            .collect();
        if let [point] = points.as_slice() {
            painter.circle_filled(*point, width * 0.5, ink);
        } else {
            painter.add(egui::Shape::line(points, (width, ink)));
        }
    }
    let participants = sc.participants();
    for click in participants.clicks().into_iter().filter(|c| c.screen_id == screen) {
        use crate::protocol::participants::button;
        let tint = match click.button {
            button::LEFT => Color32::from_rgb(0x3B, 0x82, 0xF6),
            button::RIGHT => Color32::from_rgb(0xF9, 0x73, 0x16),
            _ => Color32::from_rgb(0x9C, 0xA3, 0xAF),
        };
        let pos = rect.min + rect.size() * vec2(click.x, click.y);
        let fade = 1.0 - click.progress.clamp(0.0, 1.0);
        painter.circle_stroke(pos, 6.0 + 16.0 * (1.0 - fade * fade), (2.5, tint.gamma_multiply(fade)));
    }
    for p in participants
        .pointers()
        .into_iter()
        .filter(|p| p.screen_id == screen)
    {
        let pos = rect.min + rect.size() * vec2(p.x, p.y);
        let tint = color(0xff000000 | p.color).gamma_multiply(p.opacity);
        if !p.you && !p.controlling {
            painter.circle(pos, 5., tint, (1., Color32::BLACK.gamma_multiply(p.opacity)));
        }
        painter.text(
            pos + vec2(8., 0.),
            egui::Align2::LEFT_CENTER,
            p.nickname,
            egui::FontId::proportional(13.),
            tint,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_rectangle_preserve_reversed_drag() {
        let a = pos2(40., 30.);
        let b = pos2(5., 10.);
        assert_eq!(build_line_points(a, b), [a, b]);
        assert_eq!(
            build_rect_points(a, b),
            [a, pos2(5., 30.), b, pos2(40., 10.), a]
        );
    }

    #[test]
    fn ellipse_closes_and_touches_all_four_bounds() {
        let rect = Rect::from_min_max(pos2(10., 5.), pos2(110., 55.));
        let points = build_ellipse_points(rect.max, rect.min);
        assert_eq!(points.first(), points.last());
        assert_eq!(Rect::from_points(&points), rect);
    }

    #[test]
    fn arrow_has_symmetric_wings_and_handles_a_click() {
        let a = Pos2::ZERO;
        let b = pos2(100., 0.);
        let points = build_arrow_points(a, b);
        assert_eq!(points, [a, b, pos2(80., 10.), b, pos2(80., -10.)]);
        assert!(build_arrow_points(a, a).iter().all(|p| *p == a));
    }

    #[test]
    fn hit_test_measures_segments_dots_and_scaled_width_in_canvas_space() {
        let rect = Rect::from_min_max(pos2(20., 50.), pos2(220., 150.));
        let mut stroke = Stroke {
            id: 1,
            screen: 0,
            style: Style::default(),
            points: vec![normalize(rect, rect.min)],
        };
        assert_eq!(hit_test_stroke(&stroke, rect, rect.min, 1.), Some(0.));
        stroke.points.push(stroke.points[0]);
        stroke.points.push(normalize(rect, rect.right_top()));
        assert_eq!(
            hit_test_stroke(&stroke, rect, pos2(120., 53.), 1.),
            Some(3.)
        );
        assert_eq!(hit_test_stroke(&stroke, rect, pos2(120., 58.), 1.), None);
        assert_eq!(
            hit_test_stroke(&stroke, rect, pos2(120., 58.), 2.),
            Some(8.)
        );
        assert_eq!(hit_test_stroke(&stroke, rect, pos2(230., 50.), 1.), None);
    }
}
