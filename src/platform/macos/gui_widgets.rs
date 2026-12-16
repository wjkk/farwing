//! Control Center primitives mirroring application/app/view.rs and device_list.rs.
use super::*;

pub(super) fn singleline_input(value: &mut String) -> egui::TextEdit<'_> {
    crate::ui::controls::singleline(value, crate::ui::controls::HEIGHT)
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Monitor,
    Settings,
    Refresh,
    Info,
    Assist,
    Edit,
    Logout,
    Logs,
    Keyboard,
    Diagnostics,
    Friends,
    /// This device and who may connect to it.
    Host,
    /// Records: a clock.
    Records,
    /// Notifications: a bell.
    Notices,
}

pub(super) fn paint_icon(p: &egui::Painter, rect: egui::Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let q = |x, y| c + vec2(x, y);
    let s = Stroke::new(1.5, color);
    match icon {
        Icon::Diagnostics => {
            p.add(egui::Shape::line(
                vec![
                    q(-10.0, 0.0),
                    q(-5.0, 0.0),
                    q(-2.0, -8.0),
                    q(2.0, 8.0),
                    q(5.0, 0.0),
                    q(10.0, 0.0),
                ],
                s,
            ));
        }
        Icon::Keyboard => crate::ui::controls::paint_keyboard(p, rect, color),
        Icon::Notices => {
            p.add(egui::Shape::closed_line(
                vec![
                    q(-7.0, 5.0),
                    q(-5.5, 2.0),
                    q(-5.5, -3.0),
                    q(-3.0, -7.0),
                    q(0.0, -8.0),
                    q(3.0, -7.0),
                    q(5.5, -3.0),
                    q(5.5, 2.0),
                    q(7.0, 5.0),
                ],
                s,
            ));
            p.line_segment([q(-2.0, 8.0), q(2.0, 8.0)], s);
        }
        Icon::Records => {
            p.circle_stroke(c, 8.5, s);
            p.add(egui::Shape::line(
                vec![q(0.0, -5.0), q(0.0, 0.0), q(4.0, 3.0)],
                s,
            ));
        }
        Icon::Friends => {
            p.circle_stroke(q(-4.0, -4.0), 3.5, s);
            p.circle_stroke(q(5.0, -2.0), 3.0, s);
            p.add(egui::Shape::line(
                vec![
                    q(-11.0, 8.0),
                    q(-9.0, 2.0),
                    q(-4.0, 1.0),
                    q(1.0, 2.0),
                    q(3.0, 8.0),
                ],
                s,
            ));
            p.add(egui::Shape::line(
                vec![q(4.0, 3.0), q(8.0, 3.5), q(10.0, 8.0)],
                s,
            ));
        }
        Icon::Logs => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(15.0, 19.0)),
                2.0,
                s,
                egui::StrokeKind::Inside,
            );
            for y in [-5.0, 0.0, 5.0] {
                p.line_segment([q(-4.0, y), q(4.0, y)], s);
            }
        }
        Icon::Host => {
            // A shield with a check: who may connect here.
            p.add(egui::Shape::closed_line(
                vec![
                    q(0.0, -10.0),
                    q(8.0, -7.0),
                    q(8.0, 0.0),
                    q(5.0, 6.0),
                    q(0.0, 10.0),
                    q(-5.0, 6.0),
                    q(-8.0, 0.0),
                    q(-8.0, -7.0),
                ],
                s,
            ));
            p.add(egui::Shape::line(
                vec![q(-4.0, 0.0), q(-1.0, 3.5), q(4.5, -3.0)],
                s,
            ));
        }
        Icon::Assist => {
            p.circle_stroke(q(-4.0, -5.0), 3.0, s);
            p.circle_stroke(q(6.0, -3.0), 2.5, s);
            p.add(egui::Shape::line(
                vec![
                    q(-10.0, 7.0),
                    q(-8.0, 1.0),
                    q(-3.0, 0.0),
                    q(2.0, 3.0),
                    q(3.0, 7.0),
                ],
                s,
            ));
            p.add(egui::Shape::line(
                vec![q(5.0, 2.0), q(9.0, 3.0), q(11.0, 7.0)],
                s,
            ));
        }
        Icon::Edit => {
            p.add(egui::Shape::closed_line(
                vec![
                    q(-8.0, 8.0),
                    q(-6.0, 2.0),
                    q(5.0, -9.0),
                    q(9.0, -5.0),
                    q(-2.0, 6.0),
                ],
                s,
            ));
        }
        Icon::Monitor => {
            p.rect_stroke(
                egui::Rect::from_center_size(q(0.0, -2.0), vec2(20.0, 14.0)),
                2.0,
                s,
                egui::StrokeKind::Inside,
            );
            p.line_segment([q(0.0, 5.0), q(0.0, 9.0)], s);
            p.line_segment([q(-5.0, 9.0), q(5.0, 9.0)], s);
        }
        Icon::Settings => {
            for (y, knob) in [(-6.0, -3.0), (0.0, 4.0), (6.0, -1.0)] {
                p.line_segment([q(-9.0, y), q(9.0, y)], s);
                p.circle_filled(q(knob, y), 2.5, color);
            }
        }
        Icon::Refresh => {
            let points = (0..=32)
                .map(|i| {
                    let angle = std::f32::consts::FRAC_PI_4
                        + i as f32 / 32.0 * (std::f32::consts::TAU - std::f32::consts::FRAC_PI_4);
                    q(-2.0, 0.0) + vec2(angle.cos(), angle.sin()) * 8.0
                })
                .collect();
            p.add(egui::Shape::line(points, s));
            p.add(egui::Shape::line(
                vec![q(2.0, -4.0), q(6.0, 0.0), q(10.0, -4.0)],
                s,
            ));
        }
        Icon::Info => {
            p.circle_stroke(c, 8.0, s);
            p.circle_filled(q(0.0, -3.5), 1.0, color);
            p.line_segment([q(0.0, 0.0), q(0.0, 4.0)], s);
        }
        Icon::Logout => {
            p.add(egui::Shape::line(
                vec![q(-1.0, -8.0), q(-8.0, -8.0), q(-8.0, 8.0), q(-1.0, 8.0)],
                s,
            ));
            p.line_segment([q(-2.0, 0.0), q(9.0, 0.0)], s);
            p.add(egui::Shape::line(
                vec![q(5.0, -4.0), q(9.0, 0.0), q(5.0, 4.0)],
                s,
            ));
        }
    }
}

pub(super) fn primary(label: &str) -> egui::Button<'_> {
    crate::ui::controls::primary(label).min_size(vec2(84.0, crate::ui::controls::HEIGHT))
}

pub(super) fn nav_item(
    ui: &mut egui::Ui,
    icon: Icon,
    title: &str,
    count: Option<usize>,
    locked: bool,
    selected: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::NAV_HEIGHT),
        Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            title,
        )
    });
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            theme::CONTROL_RADIUS,
            if selected { theme::SELECTED } else { SURFACE },
        );
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            Stroke::new(1.0, BLUE.gamma_multiply(0.32)),
            egui::StrokeKind::Inside,
        );
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 4.5, rect.center().y),
                vec2(3.0, 18.0),
            ),
            1.5,
            BLUE,
        );
    } else if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            Stroke::new(1.0, theme::BORDER_FOCUS),
            egui::StrokeKind::Inside,
        );
    }
    paint_icon(
        ui.painter(),
        egui::Rect::from_center_size(rect.left_center() + vec2(22.0, 0.0), vec2(22.0, 22.0)),
        icon,
        if selected { BLUE } else { MUTED },
    );
    ui.painter().text(
        rect.left_center() + vec2(44.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(crate::ui::theme::BODY),
        if locked && !selected { MUTED } else { TEXT },
    );
    if locked {
        cards::paint_lock(
            ui.painter(),
            rect.right_center() - vec2(16.0, 0.0),
            12.0,
            MUTED,
        );
    } else if let Some(count) = count {
        let color = if selected { TEXT } else { MUTED };
        let galley = ui.painter().layout_no_wrap(
            count.to_string(),
            FontId::proportional(crate::ui::theme::TINY),
            color,
        );
        let badge_w = (galley.size().x + 12.0).max(20.0);
        let badge = egui::Rect::from_center_size(
            rect.right_center() - vec2(10.0 + badge_w * 0.5, 0.0),
            vec2(badge_w, 18.0),
        );
        ui.painter().rect_filled(
            badge,
            9.0,
            if selected {
                BLUE.gamma_multiply(0.24)
            } else {
                LINE.gamma_multiply(0.65)
            },
        );
        ui.painter()
            .galley(badge.center() - galley.size() * 0.5, galley, color);
    }
    response.clicked()
}

pub(super) fn form_row(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    form_row_content(ui, label, hint, content);
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, LINE.gamma_multiply(0.55)),
    );
}

fn form_row_content(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let label_width = (ui.available_width() - 258.0).max(160.0);
        let measure = |text: &str, size: f32| {
            ui.painter()
                .layout(
                    text.to_owned(),
                    FontId::proportional(size),
                    TEXT,
                    label_width,
                )
                .size()
                .y
        };
        let mut text_height = measure(label, crate::ui::theme::BODY);
        if !hint.is_empty() {
            text_height += ui.spacing().item_spacing.y + measure(hint, crate::ui::theme::SMALL);
        }
        let height = (text_height + 16.0).max(52.0);
        ui.allocate_ui_with_layout(
            vec2(label_width, height),
            egui::Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_size(vec2(label_width, height));
                ui.add_space(((height - text_height) / 2.0).floor());
                ui.label(RichText::new(label).size(crate::ui::theme::BODY));
                if !hint.is_empty() {
                    ui.label(
                        RichText::new(hint)
                            .size(crate::ui::theme::SMALL)
                            .color(MUTED),
                    );
                }
            },
        );
        ui.with_layout(egui::Layout::right_to_left(Align::Center), content);
    });
}

pub(super) fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(14.0);
    ui.label(
        RichText::new(title)
            .size(crate::ui::theme::SECTION)
            .strong(),
    );
}

/// What a row shows; its actions are laid out by the caller.
pub(super) struct Row<'a> {
    pub title: &'a str,
    pub platform: farwing_protocol::Platform,
    /// Online, offline, being watched…
    pub status: Option<(&'a str, Color32)>,
    pub chips: &'a [(&'a str, Color32)],
    /// What the device grants this one, as icons.
    pub grants: Option<&'a [String]>,
    /// One line under the name.
    pub detail: &'a str,
    pub selected: bool,
}

const HEIGHT: f32 = 76.0;
const TILE: egui::Vec2 = egui::Vec2::new(96.0, 54.0);

pub(super) fn device_row(
    ui: &mut egui::Ui,
    row: &Row,
    actions: impl FnOnce(&mut egui::Ui),
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if row.selected {
            theme::SELECTED
        } else if response.hovered() {
            theme::HOVER
        } else {
            SURFACE
        };
        ui.painter().rect_filled(rect, theme::PANEL_RADIUS, fill);
        ui.painter().rect_stroke(
            rect,
            theme::PANEL_RADIUS,
            Stroke::new(
                1.0,
                if row.selected || response.hovered() {
                    theme::BORDER_FOCUS
                } else {
                    LINE
                },
            ),
            egui::StrokeKind::Inside,
        );
        let tile = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 12.0, rect.center().y - TILE.y / 2.0),
            TILE,
        );
        ui.painter().rect_filled(tile, 7.0, BG);
        ui.painter()
            .rect_stroke(tile, 7.0, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        let icon = egui::Rect::from_center_size(tile.center(), vec2(28.0, 28.0));
        system_icon(ui.painter(), icon, row.platform);
        // Actions first: the text gets what they leave.
        let mut buttons = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(tile.right() + 200.0, rect.top()),
                    egui::pos2(rect.right() - 14.0, rect.bottom()),
                ))
                .layout(egui::Layout::right_to_left(Align::Center)),
        );
        buttons.spacing_mut().item_spacing.x = 8.0;
        actions(&mut buttons);
        let text_right = buttons.min_rect().left() - 16.0;
        let mut text = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(
            egui::pos2(tile.right() + 14.0, rect.top() + 14.0),
            egui::pos2(text_right, rect.bottom() - 10.0),
        )));
        text.set_clip_rect(text.clip_rect().intersect(text.max_rect()));
        text.spacing_mut().item_spacing.y = 6.0;
        text.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mut reserved = 0.0;
            if let Some((status, _)) = row.status {
                reserved += ui
                    .painter()
                    .layout_no_wrap(status.into(), FontId::proportional(theme::SMALL), MUTED)
                    .size()
                    .x
                    + 22.0;
            }
            for &(label, _) in row.chips {
                reserved += ui
                    .painter()
                    .layout_no_wrap(label.into(), FontId::proportional(theme::TINY), MUTED)
                    .size()
                    .x
                    + 22.0;
            }
            if let Some(grants) = row.grants {
                reserved += 19.0 * grants.len() as f32 + 19.0;
            }
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - reserved).max(60.0));
                ui.add(egui::Label::new(RichText::new(row.title).strong()).truncate())
                    .on_hover_text(row.title);
            });
            if let Some((status, color)) = row.status {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                controls::status_dot(ui.painter(), dot.center(), 3.0, color, color == GREEN);
                ui.label(RichText::new(status).size(theme::SMALL).color(color));
            }
            for (text, color) in row.chips {
                cards::chip(ui, text, *color);
            }
            if let Some(grants) = row.grants {
                cards::caps_icons(ui, grants, t().center.no_permissions);
            }
        });
        text.add(
            egui::Label::new(RichText::new(row.detail).size(theme::SMALL).color(MUTED)).truncate(),
        );
    }
    response.clicked()
}

/// Whether `query` (already lower case) is in any of `fields`.
pub(super) fn matches(query: &str, fields: &[&str]) -> bool {
    query.is_empty()
        || fields
            .iter()
            .any(|field| field.to_lowercase().contains(query))
}
pub(super) fn empty(ui: &mut egui::Ui, title: &str) {
    cards::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).color(MUTED));
        });
        ui.add_space(10.0);
    });
}
fn system_icon(p: &egui::Painter, rect: egui::Rect, platform: farwing_protocol::Platform) {
    use farwing_protocol::Platform;
    let r = rect.shrink(rect.width() * 0.12);
    match platform {
        Platform::Windows => {
            let side = (r.width() - r.width() * 0.1) / 2.0;
            for y in 0..2 {
                for x in 0..2 {
                    p.rect_filled(
                        egui::Rect::from_min_size(
                            r.min
                                + vec2(
                                    x as f32 * (side + r.width() * 0.1),
                                    y as f32 * (side + r.width() * 0.1),
                                ),
                            vec2(side, side),
                        ),
                        1.0,
                        Color32::from_rgb(84, 163, 255),
                    );
                }
            }
        }
        Platform::Macos => {
            p.rect_filled(r, 4.0, Color32::from_rgb(109, 180, 245));
            p.rect_filled(
                egui::Rect::from_min_max(r.center_top(), r.max),
                3.0,
                Color32::from_rgb(223, 237, 250),
            );
            for x in [0.28, 0.72] {
                p.line_segment(
                    [
                        r.min + vec2(r.width() * x, r.height() * 0.3),
                        r.min + vec2(r.width() * x, r.height() * 0.43),
                    ],
                    Stroke::new(1.4, BG),
                );
            }
            p.add(egui::Shape::line(
                vec![
                    r.min + vec2(r.width() * 0.25, r.height() * 0.67),
                    r.min + vec2(r.width() * 0.5, r.height() * 0.75),
                    r.min + vec2(r.width() * 0.76, r.height() * 0.66),
                ],
                Stroke::new(1.4, BG),
            ));
        }
        Platform::Android => {
            let green = Color32::from_rgb(118, 214, 160);
            let head = egui::Rect::from_min_max(
                r.min + vec2(0.0, r.height() * 0.2),
                r.max - vec2(0.0, r.height() * 0.12),
            );
            p.rect_filled(
                head,
                egui::CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 3,
                    se: 3,
                },
                green,
            );
            for x in [0.3, 0.7] {
                p.circle_filled(
                    r.min + vec2(r.width() * x, r.height() * 0.48),
                    r.width() * 0.045,
                    BG,
                );
                p.line_segment(
                    [
                        r.min + vec2(r.width() * x, r.height() * 0.24),
                        r.min + vec2(r.width() * (if x < 0.5 { 0.15 } else { 0.85 }), 0.0),
                    ],
                    Stroke::new(1.5, green),
                );
            }
        }
        Platform::Ios => {
            p.rect_filled(r, 5.0, Color32::from_rgb(226, 230, 244));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "iOS",
                FontId::proportional(r.width() * 0.35),
                BG,
            );
        }
        Platform::Web => {
            // A globe: a browser login.
            let blue = Color32::from_rgb(84, 163, 255);
            let stroke = Stroke::new((r.width() * 0.08).max(1.2), blue);
            let c = r.center();
            let radius = r.width() * 0.46;
            p.circle_stroke(c, radius, stroke);
            p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], stroke);
            let meridian = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
                    c + vec2(a.cos() * radius * 0.45, a.sin() * radius)
                })
                .collect::<Vec<_>>();
            p.add(egui::Shape::line(meridian.clone(), stroke));
            p.add(egui::Shape::line(
                meridian
                    .iter()
                    .map(|q| egui::pos2(2.0 * c.x - q.x, q.y))
                    .collect(),
                stroke,
            ));
        }
        _ => paint_icon(p, r, Icon::Monitor, MUTED),
    }
}

pub(super) fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    controls::status_dot(ui.painter(), rect.center(), 3.0, color, color == GREEN);
}

pub(super) fn input(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    ui.add_sized(
        [ui.available_width(), theme::CONTROL_HEIGHT],
        singleline_input(value).hint_text(hint).password(password),
    )
}

pub(super) fn tabs<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        ui.spacing_mut().button_padding.y = 4.0;
        let width =
            (ui.available_width() - 6.0 - 3.0 * (options.len() - 1) as f32) / options.len() as f32;
        if width >= 150.0 {
            return cards::tabs(ui, value, options);
        }
        ui.spacing_mut().button_padding.x = 4.0;
        let mut changed = false;
        egui::Frame::new()
            .fill(SIDEBAR)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(theme::PANEL_RADIUS)
            .inner_margin(4)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for &(option, label) in options {
                        let selected = *value == option;
                        let text = if selected {
                            RichText::new(label).color(TEXT).strong()
                        } else {
                            RichText::new(label).color(MUTED)
                        };
                        let button = egui::Button::new(text)
                            .fill(if selected {
                                theme::SELECTED
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(if selected {
                                Stroke::new(1.0, theme::BORDER_FOCUS.gamma_multiply(0.8))
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(theme::CONTROL_RADIUS)
                            .truncate();
                        if ui
                            .add_sized([width, 30.0], button)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(label)
                            .clicked()
                            && !selected
                        {
                            *value = option;
                            changed = true;
                        }
                    }
                });
            });
        changed
    })
    .inner
}
