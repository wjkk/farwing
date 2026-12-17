//! Viewer HUD, exclusive top drawers and performance overlay.
use super::*;
use crate::features::stream_control::{
    DisplayChangeRequest, DisplayResolution, DisplayTopologyAction, MAX_CUSTOM_BITRATE_MBPS,
    RemoteDisplayMode, RemoteScreen, StreamControlSnapshot, StreamQuality, wire::DisplayKind,
};
use crate::features::viewing_settings::WeakNetwork;
use crate::media::{
    CodecPreference, FrameRateChoice,
    audio::{AudioSnapshot, MAX_VOLUME, encoder::Quality},
};
use crate::protocol::peer::feature;
use crate::ui::{
    controls,
    theme::{self, ACCENT, COMPACT_HEIGHT, MUTED, TEXT},
};
use egui::{Align, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HudAction {
    Drawer(ViewerDrawer),
    Control,
    Relative,
    Stats,
    Unlock,
    SecureAttention,
    Details,
    Fullscreen,
    Mini,
    Disconnect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HudTone {
    Ghost,
    Live,
    Active,
    Warn,
    Danger,
}

#[derive(Clone, Copy)]
struct HudChip {
    action: HudAction,
    label: &'static str,
    tone: HudTone,
    dot: Option<Color32>,
    enabled: bool,
    tooltip: Option<&'static str>,
}

#[derive(Clone, Copy)]
struct MenuItem {
    action: HudAction,
    label: &'static str,
    checked: bool,
    enabled: bool,
    disabled_tip: Option<&'static str>,
    divider_before: bool,
}

#[derive(Clone, Copy)]
enum HudIcon {
    Mini,
    RestoreMini,
    FullscreenEnter,
    FullscreenExit,
}

// Pure solid sRGB obsidian palette — never pass un-premultiplied RGB to `from_rgba_premultiplied`
// because the Metal egui shader uses premultiplied alpha blending (RGB > A clips to pure white).
const HUD_BAR_HEIGHT: f32 = 38.0;
const HUD_MINI_HEIGHT: f32 = 34.0;
const HUD_TRAFFIC_LIGHT_INSET: f32 = 74.0;
const HUD_BG: Color32 = Color32::from_rgb(10, 11, 16);
const HUD_DRAWER_BG: Color32 = Color32::from_rgb(15, 18, 26);
const HUD_POPUP_BG: Color32 = Color32::from_rgb(18, 21, 31);
const HUD_CARD_BG: Color32 = Color32::from_rgb(16, 19, 28);
const HUD_HAIRLINE: Color32 = Color32::from_rgb(28, 33, 46);
const HUD_DIVIDER: Color32 = Color32::from_rgb(34, 40, 56);
const HUD_SURFACE: Color32 = Color32::from_rgb(22, 26, 38);
const HUD_HOVER: Color32 = Color32::from_rgb(27, 32, 46);
const HUD_ACTIVE_BG: Color32 = Color32::from_rgb(31, 38, 70);
const HUD_ACTIVE_FG: Color32 = Color32::from_rgb(165, 180, 252);
const HUD_INDIGO: Color32 = Color32::from_rgb(112, 128, 248);
const HUD_TEXT: Color32 = Color32::from_rgb(234, 239, 248);
const HUD_MUTED: Color32 = Color32::from_rgb(148, 160, 182);
const HUD_DIM: Color32 = Color32::from_rgb(98, 110, 134);
const HUD_LIVE_BG: Color32 = Color32::from_rgb(16, 40, 32);
const HUD_LIVE_HOVER: Color32 = Color32::from_rgb(20, 52, 42);
const HUD_LIVE_FG: Color32 = Color32::from_rgb(52, 211, 153);
const HUD_WARN_BG: Color32 = Color32::from_rgb(44, 32, 16);
const HUD_WARN_HOVER: Color32 = Color32::from_rgb(56, 40, 19);
const HUD_WARN_FG: Color32 = Color32::from_rgb(251, 191, 36);
const HUD_DANGER_BG: Color32 = Color32::from_rgb(42, 20, 27);
const HUD_DANGER_HOVER: Color32 = Color32::from_rgb(190, 36, 62);
const HUD_DANGER_FG: Color32 = Color32::from_rgb(248, 113, 113);

fn apply_obsidian_visuals(ui: &mut egui::Ui) {
    controls::configure(ui.style_mut(), COMPACT_HEIGHT);
    let visuals = &mut ui.style_mut().visuals;
    visuals.panel_fill = HUD_DRAWER_BG;
    visuals.window_fill = HUD_POPUP_BG;
    visuals.window_stroke = Stroke::new(1.0, HUD_HAIRLINE);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = HUD_BG;
    visuals.faint_bg_color = HUD_SURFACE;
    visuals.selection.bg_fill = HUD_ACTIVE_BG;
    visuals.selection.stroke = Stroke::new(1.0, HUD_INDIGO);
    visuals.widgets.noninteractive.bg_fill = HUD_DRAWER_BG;
    visuals.widgets.noninteractive.weak_bg_fill = HUD_DRAWER_BG;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, HUD_HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, HUD_TEXT);
    visuals.widgets.inactive.bg_fill = HUD_SURFACE;
    visuals.widgets.inactive.weak_bg_fill = HUD_SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, HUD_HAIRLINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, HUD_TEXT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);
    visuals.widgets.hovered.bg_fill = HUD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = HUD_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, HUD_DIVIDER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
    visuals.widgets.active.bg_fill = HUD_ACTIVE_BG;
    visuals.widgets.active.weak_bg_fill = HUD_ACTIVE_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, HUD_INDIGO);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);
    visuals.widgets.open.bg_fill = HUD_ACTIVE_BG;
    visuals.widgets.open.weak_bg_fill = HUD_ACTIVE_BG;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, HUD_INDIGO);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, Color32::WHITE);
}

impl HudChip {
    fn ghost(action: HudAction, label: &'static str, active: bool) -> Self {
        Self {
            action,
            label,
            tone: if active { HudTone::Active } else { HudTone::Ghost },
            dot: None,
            enabled: true,
            tooltip: None,
        }
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        let font = FontId::proportional(12.5);
        let text_w = ui
            .painter()
            .layout_no_wrap(self.label.into(), font, HUD_TEXT)
            .size()
            .x
            .ceil();
        let dot_w = if self.dot.is_some() { 11.0 } else { 0.0 };
        text_w + dot_w + 18.0
    }

    fn draw(&self, ui: &mut egui::Ui) -> bool {
        let w = self.width(ui);
        let (rect, mut response) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
        if self.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let hovered = self.enabled && response.hovered();
        let (bg, fg) = if !self.enabled {
            (Color32::TRANSPARENT, HUD_DIM)
        } else {
            match self.tone {
                HudTone::Ghost => (
                    if hovered { HUD_HOVER } else { Color32::TRANSPARENT },
                    if hovered { HUD_TEXT } else { HUD_MUTED },
                ),
                HudTone::Active => (HUD_ACTIVE_BG, HUD_ACTIVE_FG),
                HudTone::Live => (
                    if hovered { HUD_LIVE_HOVER } else { HUD_LIVE_BG },
                    HUD_LIVE_FG,
                ),
                HudTone::Warn => (
                    if hovered { HUD_WARN_HOVER } else { HUD_WARN_BG },
                    HUD_WARN_FG,
                ),
                HudTone::Danger => (
                    if hovered { HUD_DANGER_HOVER } else { HUD_DANGER_BG },
                    if hovered { Color32::WHITE } else { HUD_DANGER_FG },
                ),
            }
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
        }
        let galley = ui
            .painter()
            .layout_no_wrap(self.label.into(), FontId::proportional(12.5), fg);
        let dot_w = if self.dot.is_some() { 11.0 } else { 0.0 };
        let content_w = dot_w + galley.size().x;
        let mut cursor_x = rect.center().x - content_w * 0.5;
        if let Some(dot_color) = self.dot {
            ui.painter()
                .circle_filled(Pos2::new(cursor_x + 3.0, rect.center().y), 2.8, dot_color);
            cursor_x += 11.0;
        }
        ui.painter().galley(
            Pos2::new(cursor_x, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
        if let Some(tip) = self.tooltip {
            response = response.on_hover_text(tip);
        }
        self.enabled && response.clicked()
    }
}

fn draw_hud_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 26.0), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [Pos2::new(x, rect.center().y - 6.5), Pos2::new(x, rect.center().y + 6.5)],
        Stroke::new(1.0, HUD_DIVIDER),
    );
}

fn draw_hud_icon_button(
    ui: &mut egui::Ui,
    icon: HudIcon,
    active: bool,
    tooltip: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let hovered = response.hovered();
    let bg = if active {
        HUD_ACTIVE_BG
    } else if hovered {
        HUD_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active {
        HUD_ACTIVE_FG
    } else if hovered {
        HUD_TEXT
    } else {
        HUD_MUTED
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.35, fg);
    let p = ui.painter();
    match icon {
        HudIcon::Mini => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(13.0, 10.0)),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            p.rect_filled(
                Rect::from_min_max(c + vec2(0.5, 0.0), c + vec2(5.0, 3.5)),
                1.0,
                fg,
            );
        }
        HudIcon::RestoreMini => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(9.5, 8.0)),
                1.5,
                stroke,
                egui::StrokeKind::Inside,
            );
            p.line(
                vec![
                    c + vec2(-2.0, -4.5),
                    c + vec2(5.5, -4.5),
                    c + vec2(5.5, 2.0),
                ],
                stroke,
            );
        }
        HudIcon::FullscreenEnter => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = c + vec2(sx * 5.5, sy * 4.5);
                p.line(
                    vec![
                        corner - vec2(sx * 3.5, 0.0),
                        corner,
                        corner - vec2(0.0, sy * 3.0),
                    ],
                    stroke,
                );
            }
        }
        HudIcon::FullscreenExit => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let inner = c + vec2(sx * 2.0, sy * 1.8);
                p.line(
                    vec![
                        inner + vec2(sx * 3.5, 0.0),
                        inner,
                        inner + vec2(0.0, sy * 3.0),
                    ],
                    stroke,
                );
            }
        }
    }
    response.clicked()
}

fn draw_more_menu(
    ui: &mut egui::Ui,
    overflow: &[HudChip],
    items: &[MenuItem],
    any_menu_active: bool,
) -> Option<HudAction> {
    let label = tr("工具", "Tools");
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(12.5), HUD_MUTED);
    let w = galley.size().x.ceil() + 26.0;
    let (rect, response) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    let hovered = response.hovered();
    let (bg, fg) = if open || any_menu_active {
        (HUD_ACTIVE_BG, HUD_ACTIVE_FG)
    } else if hovered {
        (HUD_HOVER, HUD_TEXT)
    } else {
        (Color32::TRANSPARENT, HUD_MUTED)
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
    }
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(12.5), fg);
    let tx = rect.left() + 9.0;
    ui.painter()
        .galley(Pos2::new(tx, rect.center().y - text.size().y * 0.5), text, fg);
    let cx = rect.right() - 10.0;
    let cy = rect.center().y + 0.5;
    ui.painter().line(
        vec![
            Pos2::new(cx - 3.0, cy - 1.2),
            Pos2::new(cx, cy + 1.8),
            Pos2::new(cx + 3.0, cy - 1.2),
        ],
        Stroke::new(1.3, fg),
    );

    let mut chosen = None;
    let popup_frame = egui::Frame::NONE
        .fill(HUD_POPUP_BG)
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(1.0, HUD_HAIRLINE))
        .inner_margin(egui::Margin::symmetric(6, 6));
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(popup_frame)
        .show(|ui| {
            ui.set_min_width(176.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            for chip in overflow {
                if draw_menu_row(
                    ui,
                    chip.label,
                    matches!(chip.tone, HudTone::Active | HudTone::Live),
                    chip.enabled,
                    chip.tooltip,
                ) {
                    chosen = Some(chip.action);
                    ui.close();
                }
            }
            if !overflow.is_empty() && !items.is_empty() {
                draw_menu_separator(ui);
            }
            for item in items {
                if item.divider_before {
                    draw_menu_separator(ui);
                }
                if draw_menu_row(ui, item.label, item.checked, item.enabled, item.disabled_tip) {
                    chosen = Some(item.action);
                    ui.close();
                }
            }
        });
    chosen
}

fn draw_menu_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        (rect.left() + 6.0)..=(rect.right() - 6.0),
        rect.center().y,
        Stroke::new(1.0, HUD_HAIRLINE),
    );
}

fn draw_menu_row(
    ui: &mut egui::Ui,
    label: &str,
    checked: bool,
    enabled: bool,
    disabled_tip: Option<&str>,
) -> bool {
    let w = ui.available_width().max(164.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    } else if let Some(tip) = disabled_tip {
        response = response.on_hover_text(tip);
    }
    let hovered = enabled && response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), HUD_HOVER);
    }
    let fg = if !enabled {
        HUD_DIM
    } else if checked {
        HUD_ACTIVE_FG
    } else if hovered {
        Color32::WHITE
    } else {
        HUD_TEXT
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(12.5), fg);
    ui.painter().galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    if checked {
        let rx = rect.right() - 14.0;
        let ry = rect.center().y;
        ui.painter().line(
            vec![
                Pos2::new(rx - 3.5, ry),
                Pos2::new(rx - 0.8, ry + 2.8),
                Pos2::new(rx + 4.0, ry - 2.8),
            ],
            Stroke::new(1.5, HUD_INDIGO),
        );
    }
    enabled && response.clicked()
}

struct HudBarState<'a> {
    host: &'a str,
    live: bool,
    mini: bool,
    fullscreen: bool,
    telemetry_chip: Option<&'a str>,
    primary: &'a [HudChip],
    menu_items: &'a [MenuItem],
    any_menu_active: bool,
    disconnect: &'a HudChip,
}

#[derive(Default)]
struct HudBarOutcome {
    action: Option<HudAction>,
    drag_window: bool,
    toggle_maximize: bool,
}

// Unified single-line macOS titlebar-toolbar: traffic lights on the left, live host &
// draggable empty strip in the middle, crisp borderless ghost controls on the right.
fn hud_bar(ui: &mut egui::Ui, state: &HudBarState<'_>) -> HudBarOutcome {
    let mut outcome = HudBarOutcome::default();
    let bar_h = if state.mini {
        HUD_MINI_HEIGHT
    } else {
        HUD_BAR_HEIGHT
    };
    let left_pad = if state.fullscreen {
        14.0
    } else {
        HUD_TRAFFIC_LIGHT_INSET
    };
    let right_pad = 10.0;

    let outer = egui::Frame::NONE
        .fill(HUD_BG)
        .inner_margin(egui::Margin {
            left: left_pad as i8,
            right: right_pad as i8,
            top: ((bar_h - 26.0) * 0.5).round() as i8,
            bottom: ((bar_h - 26.0) * 0.5).round() as i8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 4.0;
            let gap = ui.spacing().item_spacing.x;
            let available = ui.available_width();

            // Reserve fixed trailing controls first so primary items gracefully overflow into Tools.
            let mut fixed_right = state.disconnect.width(ui) + gap;
            if state.mini {
                fixed_right += 26.0 + gap; // restore mini icon
            } else {
                fixed_right += 26.0 + gap; // fullscreen icon
                fixed_right += 26.0 + gap; // mini icon
                fixed_right += 9.0 + gap; // vertical hairline divider
                let tools_w = ui
                    .painter()
                    .layout_no_wrap(
                        tr("工具", "Tools").into(),
                        FontId::proportional(12.5),
                        HUD_MUTED,
                    )
                    .size()
                    .x
                    .ceil()
                    + 26.0;
                if !state.menu_items.is_empty() {
                    fixed_right += tools_w + gap;
                }
            }
            let min_left = if state.mini { 72.0 } else { 120.0 };
            let mut remaining = available - fixed_right - min_left;
            let mut visible = state.primary.len();
            let total_primary: f32 = state.primary.iter().map(|c| c.width(ui) + gap).sum();
            remaining -= total_primary;
            while visible > 0 && remaining < 0.0 {
                visible -= 1;
                remaining += state.primary[visible].width(ui) + gap;
            }
            let overflow = &state.primary[visible..];
            let show_menu = !state.mini && (!state.menu_items.is_empty() || !overflow.is_empty());

            ui.allocate_ui_with_layout(
                vec2(available, 26.0),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    ui.set_height(26.0);
                    if state.disconnect.draw(ui) {
                        outcome.action = Some(state.disconnect.action);
                    }
                    if state.mini {
                        if draw_hud_icon_button(
                            ui,
                            HudIcon::RestoreMini,
                            true,
                            tr("还原窗口", "Restore window"),
                        ) {
                            outcome.action = Some(HudAction::Mini);
                        }
                    } else {
                        if draw_hud_icon_button(
                            ui,
                            if state.fullscreen {
                                HudIcon::FullscreenExit
                            } else {
                                HudIcon::FullscreenEnter
                            },
                            state.fullscreen,
                            if state.fullscreen {
                                tr("退出全屏", "Exit full screen")
                            } else {
                                tr("全屏", "Full screen")
                            },
                        ) {
                            outcome.action = Some(HudAction::Fullscreen);
                        }
                        if draw_hud_icon_button(
                            ui,
                            HudIcon::Mini,
                            false,
                            tr("迷你置顶", "Mini picture-in-picture"),
                        ) {
                            outcome.action = Some(HudAction::Mini);
                        }
                        draw_hud_divider(ui);
                        if show_menu
                            && let Some(act) = draw_more_menu(
                                ui,
                                overflow,
                                state.menu_items,
                                state.any_menu_active,
                            )
                        {
                            outcome.action = Some(act);
                        }
                        for chip in state.primary[..visible].iter().rev() {
                            if chip.draw(ui) {
                                outcome.action = Some(chip.action);
                            }
                        }
                    }

                    // Left cluster (live dot + host name + optional compact telemetry) + draggable fill.
                    let left_w = ui.available_width();
                    if left_w > 20.0 {
                        let (left_rect, drag_resp) =
                            ui.allocate_exact_size(vec2(left_w, 26.0), Sense::click_and_drag());
                        let mut x = left_rect.left() + 2.0;
                        let cy = left_rect.center().y;
                        let dot_color = if state.live { HUD_LIVE_FG } else { HUD_WARN_FG };
                        ui.painter()
                            .circle_filled(Pos2::new(x + 3.5, cy), 3.2, dot_color);
                        x += 13.0;

                        let telemetry_galley = state.telemetry_chip.and_then(|text| {
                            let g = ui.painter().layout_no_wrap(
                                text.into(),
                                FontId::proportional(11.5),
                                HUD_DIM,
                            );
                            // Only render inline telemetry when ample space exists alongside the host name.
                            if left_rect.right() - x - g.size().x > 130.0 {
                                Some(g)
                            } else {
                                None
                            }
                        });
                        let telemetry_reserve = telemetry_galley
                            .as_ref()
                            .map_or(0.0, |g| g.size().x + 20.0);
                        let host_max_w = (left_rect.right() - x - telemetry_reserve - 8.0).max(24.0);
                        let mut host_job = egui::text::LayoutJob::simple_singleline(
                            state.host.into(),
                            FontId::proportional(12.5),
                            HUD_TEXT,
                        );
                        host_job.wrap = egui::text::TextWrapping::truncate_at_width(host_max_w);
                        let host_galley = ui.painter().layout_job(host_job);
                        let host_clipped = host_galley.elided;
                        let host_clip = Rect::from_min_max(
                            Pos2::new(x, left_rect.top()),
                            Pos2::new((x + host_max_w).min(left_rect.right()), left_rect.bottom()),
                        );
                        ui.painter().with_clip_rect(host_clip).galley(
                            Pos2::new(x, cy - host_galley.size().y * 0.5),
                            host_galley.clone(),
                            HUD_TEXT,
                        );
                        x += host_galley.size().x.min(host_max_w) + 10.0;

                        let mut chip_hovered = false;
                        if let Some(tg) = telemetry_galley {
                            let chip_rect = Rect::from_min_size(
                                Pos2::new(x, cy - 10.0),
                                vec2(tg.size().x + 12.0, 20.0),
                            );
                            chip_hovered = ui.rect_contains_pointer(chip_rect);
                            if chip_hovered {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                ui.painter()
                                    .rect_filled(chip_rect, CornerRadius::same(5), HUD_HOVER);
                            }
                            let fg = if chip_hovered { HUD_ACTIVE_FG } else { HUD_DIM };
                            let tg_paint = ui.painter().layout_no_wrap(
                                state.telemetry_chip.unwrap_or_default().into(),
                                FontId::proportional(11.5),
                                fg,
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    chip_rect.left() + 6.0,
                                    cy - tg_paint.size().y * 0.5,
                                ),
                                tg_paint,
                                fg,
                            );
                        }
                        if chip_hovered && drag_resp.clicked() {
                            outcome.action = Some(HudAction::Stats);
                        } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                            outcome.drag_window = true;
                        } else if drag_resp.double_clicked_by(egui::PointerButton::Primary) {
                            outcome.toggle_maximize = true;
                        }
                        if host_clipped && ui.rect_contains_pointer(host_clip) {
                            drag_resp.on_hover_text(state.host);
                        }
                    }
                },
            );
        });

    let rect = outer.response.rect;
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, HUD_HAIRLINE));
    outcome
}

fn drawer_title_and_width(drawer: ViewerDrawer) -> (&'static str, f32) {
    match drawer {
        ViewerDrawer::Display => (tr("显示与画质", "Display & Quality"), 560.0),
        ViewerDrawer::Audio => (tr("声音与麦克风", "Audio & Microphone"), 490.0),
        ViewerDrawer::Files => (tr("文件传输", "File Transfer"), 680.0),
        ViewerDrawer::Ports => (tr("端口映射", "Port Forwarding"), 540.0),
        ViewerDrawer::Clipboard => (tr("剪贴板同步", "Clipboard Sync"), 440.0),
        ViewerDrawer::Unlock => (tr("Windows 锁屏密码", "Windows Lock Password"), 480.0),
        ViewerDrawer::Annotation => (tr("批注白板", "Annotation"), 540.0),
        ViewerDrawer::None => ("", 0.0),
    }
}

fn hud_floating_drawer(
    ctx: &egui::Context,
    canvas: egui::Rect,
    drawer: ViewerDrawer,
    content: impl FnOnce(&mut egui::Ui),
) -> (egui::Rect, bool) {
    let (title, preferred_width) = drawer_title_and_width(drawer);
    let max_w = (canvas.width() - 20.0).max(240.0);
    let width = preferred_width.min(max_w);
    let max_h = (canvas.height() - 28.0).clamp(140.0, 520.0);
    let mut closed = false;
    let frame = egui::Frame::NONE
        .fill(HUD_POPUP_BG)
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, HUD_DIVIDER))
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(150),
        })
        .inner_margin(egui::Margin::symmetric(16, 12));

    let area = egui::Area::new(egui::Id::new(("macos_viewer_floating_drawer", drawer)))
        .order(egui::Order::Middle)
        .constrain_to(canvas)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(canvas.right_top() + vec2(-10.0, 8.0))
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.set_max_width(width);
                apply_obsidian_visuals(ui);
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);

                // Popover header with title + crisp close button
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(title)
                            .size(13.0)
                            .strong()
                            .color(HUD_TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let (btn_rect, resp) =
                            ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        let resp = resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(tr("关闭 (Esc)", "Close (Esc)"));
                        if resp.hovered() {
                            ui.painter().rect_filled(btn_rect, CornerRadius::same(6), HUD_HOVER);
                        }
                        let fg = if resp.hovered() { Color32::WHITE } else { HUD_MUTED };
                        let c = btn_rect.center();
                        let r = 3.8;
                        ui.painter().line_segment(
                            [c + vec2(-r, -r), c + vec2(r, r)],
                            Stroke::new(1.4, fg),
                        );
                        ui.painter().line_segment(
                            [c + vec2(r, -r), c + vec2(-r, r)],
                            Stroke::new(1.4, fg),
                        );
                        if resp.clicked() {
                            closed = true;
                        }
                    });
                });
                let sep_rect = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover()).0;
                ui.painter().hline(
                    sep_rect.x_range(),
                    sep_rect.center().y,
                    Stroke::new(1.0, HUD_HAIRLINE),
                );

                egui::ScrollArea::vertical()
                    .max_height((max_h - 44.0).max(100.0))
                    .id_salt(drawer)
                    .show(ui, content);
            });
        });
    (area.response.rect, closed)
}

fn hud_floating_toast(ctx: &egui::Context, canvas: egui::Rect, notice: &str) {
    let max_w = (canvas.width() - 32.0).clamp(180.0, 520.0);
    egui::Area::new("macos_viewer_floating_notice".into())
        .order(egui::Order::Foreground)
        .interactable(false)
        .constrain_to(canvas)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(canvas.center_top() + vec2(0.0, 10.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(HUD_WARN_BG)
                .corner_radius(CornerRadius::same(9))
                .stroke(Stroke::new(1.0, Color32::from_rgb(104, 78, 30)))
                .inner_margin(egui::Margin::symmetric(14, 7))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.add(
                        egui::Label::new(RichText::new(notice).size(12.0).color(HUD_WARN_FG))
                            .wrap(),
                    );
                });
        });
}

fn hud_floating_telemetry(ctx: &egui::Context, canvas: egui::Rect, telemetry: &str) {
    let max_w = (canvas.width() - 24.0).clamp(200.0, 680.0);
    egui::Area::new("macos_viewer_floating_telemetry".into())
        .order(egui::Order::Middle)
        .interactable(false)
        .constrain_to(canvas)
        .pivot(egui::Align2::LEFT_TOP)
        .fixed_pos(canvas.left_top() + vec2(12.0, 10.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(HUD_CARD_BG)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, HUD_HAIRLINE))
                .inner_margin(egui::Margin::symmetric(11, 6))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.add(
                        egui::Label::new(RichText::new(telemetry).size(11.5).color(HUD_MUTED))
                            .truncate(),
                    );
                });
        });
}

impl ActiveViewer {
    pub(crate) fn draw_ui(
        &mut self,
        ui: &mut egui::Ui,
        win: &Window,
        embedded: bool,
        frame: Option<&CvPixelBuffer>,
    ) -> ViewerAction {
        let (
            track_index,
            host_name,
            route,
            status_line,
            error_msg,
            sc_opt,
            hud_notice,
            generation,
            perf,
        ) = {
            let mut s = lock_state(&self.state);
            if s.hud_notice
                .as_ref()
                .is_some_and(|(_, until)| Instant::now() >= *until)
            {
                s.hud_notice = None;
            }
            (
                s.track_index,
                s.host_name.clone(),
                s.route_details.clone(),
                s.status_line.clone(),
                s.error.clone(),
                s.stream_control.clone(),
                s.hud_notice.as_ref().map(|(msg, _)| msg.clone()),
                s.generation,
                s.perf.clone(),
            )
        };
        let sc = sc_opt.as_ref();
        let screen = sc
            .and_then(|sc| sc.mouse_screen(track_index))
            .map_or(0, |s| s.0);
        if let Some(sc) = sc {
            sc.annotation_tick();
            if let Some(error) = sc.annotation_take_error() {
                self.set_hud_notice(error);
            }
        }
        let windows = sc.is_some_and(|sc| sc.mouse().supports_system_commands());
        if sc.is_some() && self.generation != generation {
            self.generation = generation;
            self.auto_unlock_attempted = false;
            self.unlock_in_progress = Arc::new(AtomicBool::new(false));
            self.auto_control_pending = true;
            self.auto_display_restored.clear();
            self.auto_virtual_attempted = false;
            self.user_exited_virtual = false;
            self.manual_resolution_locked = false;
            self.last_auto_fit_size = None;
            self.pending_fit_size = None;
            self.input.pressed_keys.clear();
            self.input.pressed_buttons = 0;
            self.input.gesture = None;
            self.last_remote_notice_seq = 0;
            self.last_mouse_error = None;
            self.topology_sequence = None;
            self.drawer = ViewerDrawer::None;
            self.transfer = Default::default();
            self.ports = Default::default();
            self.pulling_clipboard = None;
            if let Some(sc) = sc
                && sc.device_preferences_loaded()
            {
                let dev = sc.device_preferences();
                self.relative_mouse = match dev.mouse_mode {
                    MouseMode::Remote => true,
                    MouseMode::Local => false,
                    _ => self.defaults.relative_mouse,
                };
            }
            let overrides = lock_state(&self.state).saved_input_overrides;
            self.swap_cmd_ctrl = overrides
                .and_then(|o| o.swap_cmd_ctrl)
                .unwrap_or(self.defaults.swap_cmd_ctrl);
            self.invert_scroll = overrides
                .and_then(|o| o.invert_scroll)
                .unwrap_or(self.defaults.invert_scroll);
        }
        self.poll_clipboard();
        let streaming = frame.is_some() && error_msg.is_none();
        self.maybe_auto_enable_control(streaming);
        let controlling = self.sync_control_state(streaming);
        let snap = sc.map(StreamControlHandle::snapshot);
        if let Some(snap) = &snap {
            if let Some((seq, notice, _)) = &snap.remote_notice
                && *seq != self.last_remote_notice_seq
            {
                self.last_remote_notice_seq = *seq;
                self.set_hud_notice(notice);
            }
            if snap.mouse_error != self.last_mouse_error {
                if let Some(err) = &snap.mouse_error {
                    self.set_hud_notice(format!("键鼠输入异常：{err}"));
                }
                self.last_mouse_error.clone_from(&snap.mouse_error);
            }
            // Creation and removal can both move the viewer to another track.
            if snap.topology.reported
                && snap.topology.sequence != self.topology_sequence
                && let Some(id) = snap.topology.selected_screen
            {
                self.topology_sequence = snap.topology.sequence;
                self.switch_screen(id);
            }
        }
        self.maybe_auto_unlock(controlling, sc);
        let saved_cred = if windows {
            self.saved_unlock_cred()
        } else {
            None
        };
        let mut want_disconnect = false;
        let mut want_retry = false;
        let perf = perf.map(|monitor| monitor.snapshot());
        let audio = sc.map(|sc| sc.audio().snapshot());
        let host = if host_name.is_empty() {
            self.target.display_label()
        } else {
            host_name
        };
        use HudAction::*;
        let mini = self.mini_restore.is_some();
        let fullscreen = win.fullscreen().is_some();
        let mut primary = Vec::new();
        let mut menu_items = Vec::new();
        let mut any_menu_active = self.perf_overlay_open
            || self.hud_expanded
            || self.relative_mouse
            || matches!(
                self.drawer,
                ViewerDrawer::Annotation
                    | ViewerDrawer::Clipboard
                    | ViewerDrawer::Ports
                    | ViewerDrawer::Unlock
            );

        if !mini && let (Some(sc), Some(audio)) = (sc, audio.as_ref()) {
            let recovering = sc.mouse().transport_recovering();
            primary.push(HudChip {
                action: Control,
                label: if controlling {
                    tr("控制中", "Control")
                } else if recovering {
                    tr("恢复控制…", "Recovering…")
                } else {
                    tr("仅观看", "View")
                },
                tone: if controlling {
                    HudTone::Live
                } else if recovering {
                    HudTone::Warn
                } else {
                    HudTone::Ghost
                },
                dot: Some(if controlling {
                    HUD_LIVE_FG
                } else if recovering {
                    HUD_WARN_FG
                } else {
                    HUD_DIM
                }),
                enabled: true,
                tooltip: Some(if controlling {
                    tr("点击切换为仅观看", "Click to switch to view-only")
                } else if recovering {
                    tr("网络短暂抖动，正在自动恢复键鼠控制", "Network jitter; automatically restoring control")
                } else {
                    tr("点击开启键鼠控制", "Click to enable keyboard & mouse control")
                }),
            });

            if windows {
                let busy = self.unlock_in_progress.load(Ordering::Acquire);
                let host_locked = sc.host_locked() == Some(true);
                if host_locked || busy {
                    primary.push(HudChip {
                        action: Unlock,
                        label: if busy {
                            tr("解锁中…", "Unlocking…")
                        } else {
                            tr("一键解锁", "Unlock")
                        },
                        tone: HudTone::Warn,
                        dot: None,
                        enabled: !busy,
                        tooltip: Some(tr("自动解锁 Windows 锁屏", "Auto-unlock Windows lock screen")),
                    });
                }
            }

            primary.push(HudChip::ghost(
                Drawer(ViewerDrawer::Display),
                tr("显示", "Display"),
                self.drawer == ViewerDrawer::Display,
            ));

            let muted = sc.audio().settings().muted;
            let audio_warn = !muted && streaming && !audio.receiving;
            primary.push(HudChip {
                action: Drawer(ViewerDrawer::Audio),
                label: if muted {
                    tr("静音", "Muted")
                } else {
                    tr("声音", "Audio")
                },
                tone: if self.drawer == ViewerDrawer::Audio {
                    HudTone::Active
                } else {
                    HudTone::Ghost
                },
                dot: if muted {
                    Some(HUD_DIM)
                } else if audio_warn {
                    Some(HUD_WARN_FG)
                } else {
                    None
                },
                enabled: true,
                tooltip: if audio_warn {
                    Some(tr("未收到远端音频流", "No remote audio stream"))
                } else {
                    None
                },
            });

            primary.push(HudChip::ghost(
                Drawer(ViewerDrawer::Files),
                tr("文件", "Files"),
                self.drawer == ViewerDrawer::Files,
            ));

            if sc.annotation_snapshot().supported || sc.peer_supports(feature::ANNOTATION) {
                menu_items.push(MenuItem {
                    action: Drawer(ViewerDrawer::Annotation),
                    label: tr("批注白板", "Annotation"),
                    checked: self.drawer == ViewerDrawer::Annotation,
                    enabled: true,
                    disabled_tip: None,
                    divider_before: false,
                });
            }
            menu_items.push(MenuItem {
                action: Drawer(ViewerDrawer::Clipboard),
                label: tr("剪贴板同步", "Clipboard"),
                checked: self.drawer == ViewerDrawer::Clipboard,
                enabled: true,
                disabled_tip: None,
                divider_before: false,
            });
            menu_items.push(MenuItem {
                action: Drawer(ViewerDrawer::Ports),
                label: tr("端口映射", "Port forwarding"),
                checked: self.drawer == ViewerDrawer::Ports,
                enabled: true,
                disabled_tip: None,
                divider_before: false,
            });
            menu_items.push(MenuItem {
                action: Relative,
                label: tr("相对鼠标模式", "Relative mouse"),
                checked: self.relative_mouse,
                enabled: true,
                disabled_tip: None,
                divider_before: true,
            });
            menu_items.push(MenuItem {
                action: Stats,
                label: tr("性能监控浮层", "Performance overlay"),
                checked: self.perf_overlay_open,
                enabled: true,
                disabled_tip: None,
                divider_before: false,
            });
            menu_items.push(MenuItem {
                action: Details,
                label: tr("详细连接栏", "Telemetry bar"),
                checked: self.hud_expanded,
                enabled: true,
                disabled_tip: None,
                divider_before: false,
            });
            if windows {
                let busy = self.unlock_in_progress.load(Ordering::Acquire);
                menu_items.push(MenuItem {
                    action: Unlock,
                    label: if busy {
                        tr("正在解锁…", "Unlocking…")
                    } else {
                        tr("一键解锁锁屏", "Quick unlock")
                    },
                    checked: false,
                    enabled: !busy,
                    disabled_tip: None,
                    divider_before: true,
                });
                menu_items.push(MenuItem {
                    action: Drawer(ViewerDrawer::Unlock),
                    label: if saved_cred.is_some() {
                        tr("锁屏密码 (已保存)", "Lock password (saved)")
                    } else {
                        tr("设置锁屏密码", "Set lock password")
                    },
                    checked: self.drawer == ViewerDrawer::Unlock,
                    enabled: true,
                    disabled_tip: None,
                    divider_before: false,
                });
                menu_items.push(MenuItem {
                    action: SecureAttention,
                    label: tr("发送 Ctrl+Alt+Del", "Send Ctrl+Alt+Del"),
                    checked: false,
                    enabled: sc.peer_supports(feature::INPUT_SAS),
                    disabled_tip: Some(tr(
                        "被控未安装后台服务或输入驱动，无法发送 Ctrl+Alt+Del",
                        "The host requires the background service or input driver",
                    )),
                    divider_before: false,
                });
            }
        } else {
            any_menu_active = false;
        }

        let disconnect = HudChip {
            action: Disconnect,
            label: tr("断开", "End"),
            tone: HudTone::Danger,
            dot: None,
            enabled: true,
            tooltip: Some(if embedded && !mini {
                tr("断开并返回控制中心", "Disconnect and return")
            } else {
                tr("断开连接", "Disconnect")
            }),
        };

        let telemetry_chip = if !mini
            && streaming
            && let (Some(perf), Some(pb)) = (&perf, frame)
        {
            if perf.decode_fps >= 0.5 {
                Some(format!("{}×{} · {:.0} fps", pb.width, pb.height, perf.decode_fps))
            } else {
                Some(format!("{}×{}", pb.width, pb.height))
            }
        } else {
            None
        };

        let spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar_outcome = hud_bar(
            ui,
            &HudBarState {
                host: &host,
                live: streaming,
                mini,
                fullscreen,
                telemetry_chip: telemetry_chip.as_deref(),
                primary: &primary,
                menu_items: &menu_items,
                any_menu_active,
                disconnect: &disconnect,
            },
        );
        if bar_outcome.drag_window {
            let _ = win.drag_window();
        } else if bar_outcome.toggle_maximize {
            win.set_maximized(!win.is_maximized());
        }
        match bar_outcome.action {
            Some(Disconnect) => want_disconnect = true,
            Some(Mini) => self.toggle_mini(win, embedded),
            Some(Fullscreen) => win.set_fullscreen(
                win.fullscreen()
                    .is_none()
                    .then_some(winit::window::Fullscreen::Borderless(None)),
            ),
            Some(Details) => self.hud_expanded = !self.hud_expanded,
            Some(Control) => self.toggle_control(),
            Some(Relative) => self.toggle_relative(),
            Some(Stats) => self.perf_overlay_open = !self.perf_overlay_open,
            Some(SecureAttention) => self.send_ctrl_alt_del(),
            Some(Unlock) => {
                if let Some(cred) = &saved_cred {
                    self.drawer = ViewerDrawer::None;
                    self.trigger_unlock(cred.password.clone(), false);
                } else {
                    self.drawer = ViewerDrawer::Unlock;
                    self.set_hud_notice(tr(
                        "请先输入并保存此 Windows 主机的登录密码",
                        "Enter and save the Windows password first",
                    ));
                }
            }
            Some(Drawer(drawer)) => {
                self.toggle_drawer(drawer);
                if self.drawer == ViewerDrawer::Display
                    && let Some(snap) = &snap
                {
                    self.custom_bitrate = snap.settings.custom_bitrate_mbps;
                }
                if self.drawer == ViewerDrawer::Audio
                    && let Some(sc) = sc
                {
                    let _ = sc.audio().refresh_output_devices();
                    if sc.microphone_available() {
                        let _ = sc.microphone().refresh_input_devices();
                    }
                }
            }
            None => {}
        }

        ui.spacing_mut().item_spacing.y = spacing;
        // Metal video viewport inset is strictly the fixed top HUD bar height so opening
        // Display / Audio / Files / Tools popovers, telemetry, or toasts NEVER shifts or
        // resizes the remote desktop canvas.
        let canvas = ui.available_rect_before_wrap();
        self.top_inset_px = (canvas.top() * ui.ctx().pixels_per_point()).ceil();
        self.input.overlay_block = None;
        if let Some(sc) = sc {
            let rect = canvas_rect(win, frame, self.top_inset_px);
            self.input.overlay(ui, sc, screen, rect);
        } else {
            self.input.canvas = egui::Rect::NOTHING;
        }
        if let (Some(sc), Some(snap)) = (sc, &snap)
            && streaming
        {
            let handled_virtual = self.maybe_auto_fit_virtual_display(sc, snap, canvas, mini);
            if !handled_virtual {
                self.maybe_auto_restore_display(sc, snap);
            }
        }

        if self.hud_expanded
            && let (Some(perf), Some(pb)) = (&perf, frame)
        {
            let telemetry = format!(
                "{} · {} · {}×{} · {:.0} FPS · {} {:.1} ms · {}",
                perf.video_codec,
                perf.decoder,
                pb.width,
                pb.height,
                perf.decode_fps,
                tr("解码", "Decode"),
                perf.decode_pipeline_delay_ms,
                route
            );
            hud_floating_telemetry(ui.ctx(), canvas, &telemetry);
        }

        if self.drawer != ViewerDrawer::None
            && let (Some(sc), Some(snap), Some(audio)) = (sc, &snap, &audio)
        {
            let drawer = self.drawer;
            let (rect, closed) = hud_floating_drawer(ui.ctx(), canvas, drawer, |ui| match drawer {
                ViewerDrawer::Display => self.display_drawer(ui, sc, snap, canvas),
                ViewerDrawer::Annotation => {
                    let result = self.tools.drawer(ui, sc, INPUT_OWNER, screen);
                    self.report_error(result);
                }
                ViewerDrawer::Audio => self.audio_drawer(ui, sc, audio, streaming),
                ViewerDrawer::Unlock => {
                    self.unlock_drawer(ui, saved_cred.as_ref(), sc.host_locked())
                }
                ViewerDrawer::Files => self.files_drawer(ui, sc),
                ViewerDrawer::Ports => self.ports_drawer(ui),
                ViewerDrawer::Clipboard => self.clipboard_drawer(ui, sc),
                ViewerDrawer::None => {}
            });
            if closed {
                self.drawer = ViewerDrawer::None;
                self.input.overlay_block = None;
            } else {
                self.input.overlay_block = Some(rect);
            }
        }

        if let Some(notice) = hud_notice {
            hud_floating_toast(ui.ctx(), canvas, &notice);
        }
        if self.perf_overlay_open
            && let (Some(perf), Some(audio), Some(pb)) = (&perf, &audio, &frame)
        {
            performance_overlay(ui, self.input.canvas, pb, perf, audio);
        }

        // Center obsidian status/error card when no video frame has arrived yet
        if frame.is_none() || error_msg.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(HUD_BG))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.32).max(28.0));
                        egui::Frame::NONE
                            .fill(HUD_CARD_BG)
                            .corner_radius(CornerRadius::same(14))
                            .stroke(Stroke::new(1.0, HUD_HAIRLINE))
                            .inner_margin(egui::Margin::symmetric(28, 22))
                            .show(ui, |ui| {
                                ui.set_max_width(440.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(&host)
                                            .size(15.0)
                                            .strong()
                                            .color(HUD_TEXT),
                                    );
                                    ui.add_space(10.0);
                                    if let Some(err) = &error_msg {
                                        ui.label(RichText::new(err).size(13.5).color(theme::RED));
                                        ui.add_space(16.0);
                                        ui.horizontal(|ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(tr("重试连接", "Retry"))
                                                            .color(Color32::WHITE)
                                                            .strong(),
                                                    )
                                                    .fill(HUD_ACTIVE_BG)
                                                    .stroke(Stroke::new(1.0, HUD_INDIGO))
                                                    .corner_radius(CornerRadius::same(8))
                                                    .min_size(vec2(96.0, 32.0)),
                                                )
                                                .clicked()
                                            {
                                                want_retry = true;
                                            }
                                            ui.add_space(8.0);
                                            let back_label = if embedded {
                                                tr("返回主界面", "Back to Workspace")
                                            } else {
                                                tr("关闭窗口", "Close window")
                                            };
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(back_label).color(HUD_TEXT),
                                                    )
                                                    .fill(HUD_SURFACE)
                                                    .stroke(Stroke::new(1.0, HUD_HAIRLINE))
                                                    .corner_radius(CornerRadius::same(8))
                                                    .min_size(vec2(104.0, 32.0)),
                                                )
                                                .clicked()
                                            {
                                                want_disconnect = true;
                                            }
                                        });
                                    } else {
                                        ui.add(egui::Spinner::new().size(22.0).color(HUD_INDIGO));
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new(if status_line.is_empty() {
                                                tr("正在建立低延迟加密通道…", "Establishing encrypted stream…")
                                            } else {
                                                &status_line
                                            })
                                            .size(13.5)
                                            .color(HUD_MUTED),
                                        );
                                    }
                                });
                            });
                    });
                });
        }

        if self.hovering_files {
            self.drop_banner(ui, canvas);
        }
        if streaming && !self.drawer.accepts_text() {
            ui.ctx().memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
        if want_retry {
            ViewerAction::Retry
        } else if want_disconnect {
            self.cancel.cancel();
            ViewerAction::Disconnect
        } else {
            ViewerAction::None
        }
    }

    fn clipboard_drawer(&mut self, ui: &mut egui::Ui, sc: &StreamControlHandle) {
        let mut status = sc.clipboard().snapshot();
        ui.horizontal_wrapped(|ui| {
            ui.strong(if status.auto { "自动同步中" } else if status.active { "已连接 · 手动同步" } else { "剪贴板未就绪" });
            if ui.checkbox(&mut status.enabled, "自动同步剪贴板").changed() {
                self.report_error(sc.set_clipboard_enabled(status.enabled));
            }
            if ui.checkbox(&mut status.files, "允许同步文件剪贴板").changed() {
                sc.set_clipboard_files(status.files);
            }
            if ui.add_enabled(status.active && self.pulling_clipboard.is_none(),
                egui::Button::new("手动拉取远端剪贴板")).clicked()
            {
                // pull waits for a wire response. Keep the event loop responsive.
                let (tx, rx) = oneshot::channel();
                let clipboard = sc.clipboard().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(clipboard.pull());
                });
                self.pulling_clipboard = Some(rx);
            }
            if self.pulling_clipboard.is_some() { ui.spinner(); }
        });
        if let Some(error) = status.error {
            ui.colored_label(theme::RED, error);
        }
    }

    fn poll_clipboard(&mut self) {
        let Some(rx) = &mut self.pulling_clipboard else { return };
        let message = match rx.try_recv() {
            Ok(Ok(count)) => format!("已收到远端剪贴板的 {count} 种格式，正在同步"),
            Ok(Err(error)) => format!("拉取剪贴板失败：{error:#}"),
            Err(oneshot::error::TryRecvError::Empty) => return,
            Err(oneshot::error::TryRecvError::Closed) => "拉取剪贴板已中断".into(),
        };
        self.pulling_clipboard = None;
        self.set_hud_notice(message);
    }

    fn toggle_drawer(&mut self, drawer: ViewerDrawer) {
        self.drawer = if self.drawer == drawer {
            ViewerDrawer::None
        } else {
            drawer
        };
    }

    fn toggle_relative(&mut self) {
        self.relative_mouse = !self.relative_mouse;
        if self.controlling {
            let mode = if self.relative_mouse {
                MouseMode::Remote
            } else {
                MouseMode::Local
            };
            if let Some((sc, _)) = self.current_screen_id()
                && let Err(error) = sc.set_mouse_mode(mode)
            {
                self.relative_mouse = !self.relative_mouse;
                self.set_hud_notice(format!("鼠标模式切换失败：{error:#}"));
            }
        }
    }

    fn unlock_drawer(
        &mut self,
        ui: &mut egui::Ui,
        saved_cred: Option<&UnlockCredential>,
        host_locked: Option<bool>,
    ) {
        let mut want_save_only = false;
        let mut want_save_and_unlock = false;
        let mut want_clear_pwd = false;
        let mut want_close_drawer = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Windows 登录密码：").color(TEXT));
            let hint = if saved_cred.is_some() {
                "已保存（留空沿用旧密码，输入则更新）"
            } else {
                "输入 Windows 登录密码（仅存本机 0600 保险库）"
            };
            let resp = ui.add(
                controls::singleline(&mut self.unlock_password_input,COMPACT_HEIGHT)
                    .password(true)
                    .hint_text(hint)
                    .desired_width(240.0),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                want_save_and_unlock = true;
            }
            ui.checkbox(&mut self.unlock_auto_enabled, "下次锁屏自动解锁");
            if ui.add(controls::primary("保存并解锁")).clicked() {
                want_save_and_unlock = true;
            }
            if ui.button("仅保存").clicked() {
                want_save_only = true;
            }
            if saved_cred.is_some() && ui.button("清除").clicked() {
                want_clear_pwd = true;
            }
            if ui.button("收起").clicked() {
                want_close_drawer = true;
            }
            let lock_tag = match host_locked {
                Some(true) => "状态：远端已锁屏",
                Some(false) => "状态：远端已解锁",
                None => "状态：旧版被控端（仅支持手动一键解锁）",
            };
            ui.label(
                egui::RichText::new(lock_tag)
                    .size(12.0)
                    .color(MUTED),
            );
        });

        if want_clear_pwd {
            self.clear_unlock_cred();
            self.set_hud_notice("已清除本机保存的解锁密码");
        }
        if want_save_only || want_save_and_unlock {
            let effective_pwd = if !self.unlock_password_input.is_empty() {
                Some(self.unlock_password_input.clone())
            } else {
                saved_cred.as_ref().map(|c| c.password.clone())
            };
            match effective_pwd {
                Some(pwd) => match self.save_unlock_cred(&pwd, self.unlock_auto_enabled) {
                    Ok(()) => {
                        self.unlock_password_input.clear();
                        self.drawer = ViewerDrawer::None;
                        if want_save_and_unlock {
                            self.trigger_unlock(pwd, false);
                        } else {
                            self.set_hud_notice("已保存 Windows 解锁密码到本机保险库");
                        }
                    }
                    Err(error) => {
                        self.set_hud_notice(format!("保存失败：{error:#}"));
                    }
                },
                None => {
                    self.set_hud_notice("请先输入 Windows 登录密码");
                }
            }
        }
        if want_close_drawer {
            self.drawer = ViewerDrawer::None;
        }
    }

    fn report_error<T>(&mut self, result: Result<T>) {
        if let Err(error) = result {
            self.set_hud_notice(format!("{error:#}"));
        }
    }

    fn switch_screen(&mut self, id: i32) {
        let sender = lock_state(&self.state).commands.clone();
        if sender.is_none_or(|tx| tx.send(ViewerCommand::SwitchScreen(id)).is_err()) {
            self.set_hud_notice("视频连接尚未就绪");
        }
    }

    fn display_drawer(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
        canvas: egui::Rect,
    ) {
        let fit_mode = fit_virtual_resolution(canvas.width(), canvas.height());
        let selected = snap.remote_display.map(|d| d.screen_id);
        let active_screen = snap
            .screens
            .iter()
            .find(|screen| Some(screen.id) == selected);
        let is_exclusive = active_screen.is_some_and(|s| s.display.kind == DisplayKind::Exclusive);
        let is_virtual = active_screen.is_some_and(|s| s.display.kind == DisplayKind::Virtual);
        let supports_virtual = snap.topology_support.enter
            || snap.topology_support.exit
            || snap.topology_support.create
            || is_exclusive
            || is_virtual;

        if supports_virtual {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("虚拟屏", "Virtual"));
                if ui
                    .checkbox(
                        &mut self.auto_virtual_display,
                        tr("默认启用铺满虚拟屏（随窗口自适应）", "Auto full-fit virtual display"),
                    )
                    .changed()
                {
                    if self.auto_virtual_display {
                        self.user_exited_virtual = false;
                        self.auto_virtual_attempted = false;
                        self.manual_resolution_locked = false;
                        self.last_auto_fit_size = None;
                        self.pending_fit_size = None;
                    }
                }
                if is_exclusive {
                    ui.label(
                        RichText::new(tr("已铺满", "Full-fit"))
                            .size(11.5)
                            .color(HUD_LIVE_FG),
                    );
                    if snap.topology_support.exit
                        && let Some(screen) = active_screen
                        && ui.button(tr("退出虚拟屏", "Exit Virtual")).clicked()
                    {
                        self.user_exited_virtual = true;
                        self.last_auto_fit_size = None;
                        self.pending_fit_size = None;
                        self.report_error(
                            sc.apply_display_topology(screen.id, DisplayTopologyAction::Exit),
                        );
                    }
                } else if snap.topology_support.enter
                    && let Some(screen) = active_screen
                    && ui
                        .button(format!(
                            "{} ({}×{})",
                            tr("切换铺满虚拟屏", "Use Full-Fit Virtual"),
                            fit_mode.width,
                            fit_mode.height
                        ))
                        .clicked()
                {
                    self.user_exited_virtual = false;
                    self.auto_virtual_attempted = true;
                    self.manual_resolution_locked = false;
                    self.last_auto_fit_size = Some((fit_mode.width, fit_mode.height));
                    self.report_error(sc.apply_display_topology(
                        screen.id,
                        DisplayTopologyAction::Enter {
                            width: fit_mode.width,
                            height: fit_mode.height,
                            dpi: 100,
                        },
                    ));
                }
            });
        }

        if snap.screens.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.strong("屏幕");
                for screen in &snap.screens {
                    let name = if screen.name.is_empty() {
                        format!("#{}", screen.id)
                    } else {
                        screen.name.clone()
                    };
                    let primary = if screen.primary { " [主]" } else { "" };
                    let label = format!("{name} {}x{}{primary}", screen.width, screen.height);
                    let active = Some(screen.id) == selected;
                    if ui.selectable_label(active, label).clicked() && !active {
                        self.switch_screen(screen.id);
                    }
                    if ui.button(tr("独立窗口", "Popout")).clicked() {
                        self.popout_request = Some(screen.id);
                    }
                }
            });
        }
        if let Some(screen) = active_screen {
            if snap.display_settings_supported {
                self.resolution_controls(ui, sc, snap, screen, fit_mode);
            }
            let screen_id = screen.id;
            if snap.topology_support.create || screen.display.kind == DisplayKind::Virtual {
                ui.horizontal_wrapped(|ui| {
                    if snap.topology_support.create
                        && ui
                            .button(format!(
                                "{} ({}×{})",
                                tr("新增虚拟屏", "Add Virtual Screen"),
                                fit_mode.width,
                                fit_mode.height
                            ))
                            .clicked()
                    {
                        self.report_error(sc.apply_display_topology(
                            screen_id,
                            DisplayTopologyAction::Create {
                                width: fit_mode.width,
                                height: fit_mode.height,
                            },
                        ));
                    }
                    if screen.display.kind == DisplayKind::Virtual
                        && ui.button("移除当前虚拟屏").clicked()
                    {
                        self.report_error(sc.apply_display_topology(
                            screen_id,
                            DisplayTopologyAction::Remove { screen_id },
                        ));
                    }
                });
            }
            if let Some(status) = snap.display_changes.get(&screen_id) {
                status_line(ui, &status.message, status.error);
            }
        }
        status_line(ui, &snap.topology.message, snap.topology.error);
        self.quality_controls(ui, sc, snap);
        self.transport_controls(ui, sc, snap);
        ui.horizontal_wrapped(|ui| {
            ui.strong("输入");
            let swap_changed = ui
                .checkbox(
                    &mut self.swap_cmd_ctrl,
                    tr("Cmd ↔ Ctrl 智能映射 (连 Windows)", "Swap Cmd / Ctrl (Windows)"),
                )
                .changed();
            let scroll_changed = ui
                .checkbox(&mut self.invert_scroll, "反转滚轮方向")
                .changed();
            if swap_changed || scroll_changed {
                self.persist_input_overrides();
            }
        });
        if let Some(error) = &snap.last_error {
            status_line(ui, error, true);
        }
    }

    fn resolution_controls(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
        screen: &RemoteScreen,
        fit_mode: RemoteDisplayMode,
    ) {
        let display = &screen.display;
        let mut resolution = None;
        let mut picked_auto_fit = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "分辨率 {} · DPI {}%",
                display.current.label(),
                display.current_dpi
            ));
            if ui.button("跟随本机比例").clicked() {
                if display.resizable() {
                    picked_auto_fit = true;
                    resolution = Some(DisplayResolution::Mode(fit_mode));
                } else {
                    resolution = Some(DisplayResolution::FollowLocal {
                        width: snap.local_display.width,
                        height: snap.local_display.height,
                    });
                }
            }
            if display.initial.is_some() && ui.button("恢复初始").clicked() {
                resolution = Some(DisplayResolution::Initial);
            }
            if display.resizable() {
                let (width, height) = &mut self.custom_resolution;
                ui.add(
                    egui::TextEdit::singleline(width)
                        .hint_text("宽")
                        .desired_width(56.0),
                );
                ui.label("×");
                ui.add(
                    egui::TextEdit::singleline(height)
                        .hint_text("高")
                        .desired_width(56.0),
                );
                if ui.button("应用").clicked() {
                    match (width.trim().parse::<u32>(), height.trim().parse::<u32>()) {
                        (Ok(width @ 2..=16384), Ok(height @ 2..=16384)) => {
                            resolution =
                                Some(DisplayResolution::Mode(RemoteDisplayMode { width, height }));
                        }
                        _ => self.set_hud_notice("宽度和高度须在 2 至 16384 之间"),
                    }
                }
            }
        });
        if !display.modes.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for &mode in &display.modes {
                    if ui
                        .selectable_label(mode == display.current, mode.label())
                        .clicked()
                    {
                        resolution = Some(DisplayResolution::Mode(mode));
                    }
                }
            });
        }
        if let Some(choice) = resolution {
            let resolved_mode = match choice {
                DisplayResolution::Initial => None,
                other => display.mode_of(other).map(|m| (m.width, m.height)),
            };
            let result = sc.apply_display_change(
                screen.id,
                DisplayChangeRequest {
                    resolution: Some(choice),
                    dpi: None,
                },
            );
            if result.is_ok() {
                self.auto_display_restored.insert(screen.id, (true, true));
                self.manual_resolution_locked = !picked_auto_fit;
                if picked_auto_fit {
                    self.last_auto_fit_size = Some((fit_mode.width, fit_mode.height));
                    self.pending_fit_size = None;
                }
                self.persist_display_resolution(screen.id, resolved_mode);
            }
            self.report_error(result);
        }
        if snap.dpi_settings_supported && !display.dpis.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.strong("DPI");
                for &dpi in &display.dpis {
                    if ui
                        .selectable_label(dpi == display.current_dpi, format!("{dpi}%"))
                        .clicked()
                    {
                        let result = sc.apply_display_change(
                            screen.id,
                            DisplayChangeRequest {
                                resolution: None,
                                dpi: Some(dpi),
                            },
                        );
                        if result.is_ok() {
                            self.auto_display_restored.insert(screen.id, (true, true));
                            self.persist_display_dpi(screen.id, Some(dpi));
                        }
                        self.report_error(result);
                    }
                }
            });
        }
    }

    /// Automatically enter a full-fit exclusive virtual display (or adapt an existing virtual
    /// display to match the current viewport aspect ratio) so users never see boxed 4:3/5:4
    /// bars or have to dig through display settings on connect.
    ///
    /// Returns `true` if virtual-display auto-fit owns display sizing for this frame.
    fn maybe_auto_fit_virtual_display(
        &mut self,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
        canvas: egui::Rect,
        mini: bool,
    ) -> bool {
        if !self.auto_virtual_display || self.user_exited_virtual || mini || !snap.ready {
            return false;
        }
        if canvas.width() < 320.0 || canvas.height() < 200.0 {
            return false;
        }
        if snap.topology.pending {
            return true;
        }
        let Some(selected_id) = snap.remote_display.map(|d| d.screen_id) else {
            return false;
        };
        let Some(screen) = snap.screens.iter().find(|s| s.id == selected_id) else {
            return false;
        };

        let fit = fit_virtual_resolution(canvas.width(), canvas.height());
        let fit_tuple = (fit.width, fit.height);

        // Case 1: Already viewing a virtual or exclusive virtual screen -> keep it full-fit.
        if matches!(
            screen.display.kind,
            DisplayKind::Exclusive | DisplayKind::Virtual
        ) {
            self.auto_virtual_attempted = true;
            if self.manual_resolution_locked || sc.display_change_pending(selected_id) {
                return true;
            }
            let curr = screen.display.current;
            let diff_w = curr.width.abs_diff(fit.width);
            let diff_h = curr.height.abs_diff(fit.height);
            if diff_w <= 8 && diff_h <= 8 {
                self.last_auto_fit_size = Some(fit_tuple);
                self.pending_fit_size = None;
                return true;
            }
            if self.last_auto_fit_size == Some(fit_tuple) {
                return true;
            }
            let now = Instant::now();
            let ready_to_apply = if self.last_auto_fit_size.is_none() {
                true
            } else {
                match self.pending_fit_size {
                    Some((size, since)) if size == fit_tuple => {
                        now.duration_since(since) >= Duration::from_millis(450)
                    }
                    _ => {
                        self.pending_fit_size = Some((fit_tuple, now));
                        false
                    }
                }
            };
            if ready_to_apply {
                self.pending_fit_size = None;
                self.last_auto_fit_size = Some(fit_tuple);
                if let Err(error) = sc.apply_display_change(
                    selected_id,
                    DisplayChangeRequest {
                        resolution: Some(DisplayResolution::Mode(fit)),
                        dpi: None,
                    },
                ) {
                    tracing::warn!(%error, selected_id, width = fit.width, height = fit.height, "auto-fit virtual display resize failed");
                }
            }
            return true;
        }

        // Case 2: On a physical/default display -> automatically switch into full-fit virtual screen once.
        if self.auto_virtual_attempted {
            return false;
        }

        // If the host already has an active exclusive or virtual screen, switch straight to it.
        if let Some(existing_virtual) = snap
            .screens
            .iter()
            .find(|s| s.display.kind == DisplayKind::Exclusive)
            .or_else(|| {
                snap.screens
                    .iter()
                    .find(|s| s.display.kind == DisplayKind::Virtual)
            })
        {
            self.auto_virtual_attempted = true;
            self.switch_screen(existing_virtual.id);
            return true;
        }

        if snap.topology_support.enter {
            self.auto_virtual_attempted = true;
            self.last_auto_fit_size = Some(fit_tuple);
            match sc.apply_display_topology(
                selected_id,
                DisplayTopologyAction::Enter {
                    width: fit.width,
                    height: fit.height,
                    dpi: 100,
                },
            ) {
                Ok(()) => {
                    self.set_hud_notice(format!(
                        "{} {}×{}",
                        tr("已自动启用铺满虚拟屏", "Auto full-fit virtual display"),
                        fit.width,
                        fit.height
                    ));
                    return true;
                }
                Err(error) => {
                    tracing::warn!(%error, width = fit.width, height = fit.height, "auto enter exclusive virtual display failed");
                    return false;
                }
            }
        }

        if snap.topology_support.create {
            self.auto_virtual_attempted = true;
            self.last_auto_fit_size = Some(fit_tuple);
            match sc.apply_display_topology(
                selected_id,
                DisplayTopologyAction::Create {
                    width: fit.width,
                    height: fit.height,
                },
            ) {
                Ok(()) => {
                    self.set_hud_notice(format!(
                        "{} {}×{}",
                        tr("已自动创建铺满虚拟屏", "Created full-fit virtual display"),
                        fit.width,
                        fit.height
                    ));
                    return true;
                }
                Err(error) => {
                    tracing::warn!(%error, width = fit.width, height = fit.height, "auto create virtual display failed");
                    return false;
                }
            }
        }

        // Host does not support virtual displays -> fall back to saved physical resolution restore.
        self.auto_virtual_attempted = true;
        false
    }

    fn maybe_auto_restore_display(
        &mut self,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
    ) {
        if !snap.display_settings_supported {
            return;
        }
        let Some(selected_id) = snap.remote_display.map(|d| d.screen_id) else {
            return;
        };
        let Some(screen) = snap.screens.iter().find(|s| s.id == selected_id) else {
            return;
        };
        let saved = {
            let s = lock_state(&self.state);
            s.saved_displays.get(&selected_id).copied()
        };
        let Some(saved) = saved else {
            return;
        };
        if sc.display_change_pending(selected_id) {
            return;
        }
        let (res_done, dpi_done) = self
            .auto_display_restored
            .entry(selected_id)
            .or_insert((false, false));

        if !*res_done {
            *res_done = true;
            if let (Some(width), Some(height)) = (saved.width, saved.height) {
                let target = RemoteDisplayMode { width, height };
                let supported =
                    screen.display.resizable() || screen.display.modes.contains(&target);
                if screen.display.current != target && supported {
                    if let Err(error) = sc.apply_display_change(
                        selected_id,
                        DisplayChangeRequest {
                            resolution: Some(DisplayResolution::Mode(target)),
                            dpi: None,
                        },
                    ) {
                        tracing::warn!(%error, selected_id, width, height, "auto-restore resolution failed");
                    } else {
                        self.set_hud_notice(format!(
                            "{} {width}×{height}",
                            tr("已自动恢复上次分辨率", "Restoring saved resolution")
                        ));
                        return;
                    }
                }
            }
        }

        if !*dpi_done {
            *dpi_done = true;
            if let Some(dpi) = saved.dpi
                && snap.dpi_settings_supported
                && screen.display.current_dpi != dpi
                && screen.display.dpis.contains(&dpi)
                && let Err(error) = sc.apply_display_change(
                    selected_id,
                    DisplayChangeRequest {
                        resolution: None,
                        dpi: Some(dpi),
                    },
                )
            {
                tracing::warn!(%error, selected_id, dpi, "auto-restore DPI failed");
            }
        }
    }

    fn persist_display_resolution(&self, screen_id: i32, mode: Option<(u32, u32)>) {
        let (store, host_id) = {
            let mut s = lock_state(&self.state);
            let entry = s.saved_displays.entry(screen_id).or_default();
            match mode {
                Some((width, height)) => {
                    entry.width = Some(width);
                    entry.height = Some(height);
                }
                None => {
                    entry.width = None;
                    entry.height = None;
                }
            }
            if entry.is_empty() {
                s.saved_displays.remove(&screen_id);
            }
            (s.viewing_store.clone(), s.host_device_id.clone())
        };
        if let Some(store) = store
            && let Err(error) = store.save_display_resolution_sync(screen_id, mode)
        {
            tracing::warn!(%error, screen_id, "failed to save display resolution");
        }
        if !host_id.is_empty()
            && let Ok(direct_store) = ViewingSettingsStore::new("direct", &host_id)
        {
            let _ = direct_store.save_display_resolution_sync(screen_id, mode);
        }
    }

    fn persist_display_dpi(&self, screen_id: i32, dpi: Option<u32>) {
        let (store, host_id) = {
            let mut s = lock_state(&self.state);
            let entry = s.saved_displays.entry(screen_id).or_default();
            entry.dpi = dpi;
            if entry.is_empty() {
                s.saved_displays.remove(&screen_id);
            }
            (s.viewing_store.clone(), s.host_device_id.clone())
        };
        if let Some(store) = store
            && let Err(error) = store.save_display_dpi_sync(screen_id, dpi)
        {
            tracing::warn!(%error, screen_id, "failed to save display DPI");
        }
        if !host_id.is_empty()
            && let Ok(direct_store) = ViewingSettingsStore::new("direct", &host_id)
        {
            let _ = direct_store.save_display_dpi_sync(screen_id, dpi);
        }
    }

    fn persist_input_overrides(&self) {
        let overrides = SavedInputOverrides {
            swap_cmd_ctrl: Some(self.swap_cmd_ctrl),
            invert_scroll: Some(self.invert_scroll),
        };
        let store = {
            let mut s = lock_state(&self.state);
            s.saved_input_overrides = Some(overrides);
            s.viewing_store.clone()
        };
        if let Some(store) = store
            && let Err(error) = store.save_input_overrides_sync(overrides)
        {
            tracing::warn!(%error, "failed to save input overrides");
        }
    }

    fn quality_controls(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
    ) {
        let mut settings = snap.settings;
        let mut apply_custom = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("画质", "Quality"));
            if snap.true_color_supported {
                ui.checkbox(&mut settings.true_color, "YUV 4:4:4");
            }
            if snap.hdr_supported {
                let hdr = ui.add_enabled(settings.hdr || snap.hdr_unavailable.is_none(),
                    egui::Checkbox::new(&mut settings.hdr, "HDR"));
                if let Some(reason) = &snap.hdr_unavailable {
                    hdr.on_disabled_hover_text(reason);
                }
            }
            for (tier, label) in [
                (StreamQuality::Auto, snap.auto_quality_label.as_str()),
                (StreamQuality::Fast, tr("流畅", "Fast")),
                (StreamQuality::Clear, tr("高清", "Clear")),
                (StreamQuality::High, tr("超清", "High")),
                (StreamQuality::Original, tr("原画", "Original")),
            ] {
                ui.selectable_value(&mut settings.quality, tier, label);
            }
            if snap.lossless_supported && snap.lan {
                ui.selectable_value(&mut settings.quality, StreamQuality::Lossless, "无损");
            }
            if snap.custom_bitrate_supported {
                ui.selectable_value(&mut settings.quality, StreamQuality::Custom, "自定义码率");
                ui.add(
                    egui::Slider::new(&mut self.custom_bitrate, 1..=MAX_CUSTOM_BITRATE_MBPS)
                        .suffix(" Mbps"),
                );
                apply_custom = ui.button("应用").clicked();
                if apply_custom
                    || settings.quality == StreamQuality::Custom
                        && settings.quality != snap.settings.quality
                {
                    settings.quality = StreamQuality::Custom;
                    settings.custom_bitrate_mbps = self.custom_bitrate;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong("帧率");
            for choice in FrameRateChoice::available(snap.local_display) {
                ui.selectable_value(
                    &mut settings.frame_rate,
                    choice,
                    choice.label(snap.local_display),
                );
            }
        });
        if apply_custom || settings != snap.settings {
            self.report_error(sc.apply(settings));
        }
    }

    fn transport_controls(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        snap: &StreamControlSnapshot,
    ) {
        let prefs = sc.device_preferences();
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("编码", "Codec"));
            for (codec, label) in [
                (None, tr("跟随默认", "Default")),
                (Some(CodecPreference::PreferH264), "H.264"),
                (Some(CodecPreference::PreferH265), "HEVC"),
            ] {
                if ui.selectable_label(prefs.codec == codec, label).clicked() {
                    self.report_error(sc.set_codec_preference(codec));
                }
            }
            ui.separator();
            ui.strong("弱网");
            let mut policy = prefs.weak_network;
            let mut cinema = prefs.cinema;
            ui.selectable_value(&mut policy, WeakNetwork::Bitrate, "优先降码率");
            ui.selectable_value(&mut policy, WeakNetwork::FrameRate, "优先降帧率");
            ui.checkbox(&mut cinema, "影院模式");
            if policy != prefs.weak_network || cinema != prefs.cinema {
                self.report_error(sc.set_playback(policy, cinema));
            }
            let mut relay = snap.network.relay_enabled;
            if snap.network.available && ui.checkbox(&mut relay, "允许中继").changed() {
                self.report_error(sc.set_relay_enabled(relay));
            }
        });
        if let Some(error) = &snap.network.error {
            status_line(ui, error, true);
        }
    }

    fn audio_drawer(
        &mut self,
        ui: &mut egui::Ui,
        sc: &StreamControlHandle,
        snap: &AudioSnapshot,
        streaming: bool,
    ) {
        let audio = sc.audio();
        let mut settings = audio.settings();
        ui.horizontal_wrapped(|ui| {
            let mute = if settings.muted {
                "取消静音"
            } else {
                "静音"
            };
            let toggled = ui.toggle_value(&mut settings.muted, mute).changed();
            ui.label(format!("音量 {}%", settings.volume));
            let volume =
                ui.add(egui::Slider::new(&mut settings.volume, 0..=MAX_VOLUME).show_value(false));
            if toggled || volume.changed() {
                audio.set_settings(settings);
            }
            ui.label(audio_diagnostic_status(snap, streaming));
            if snap.receiving {
                ui.vertical(|ui| {
                    for level in audio.output_levels() {
                        ui.add(
                            egui::ProgressBar::new(level)
                                .desired_width(84.0)
                                .desired_height(5.0)
                                .fill(egui::Color32::from_rgb(89, 212, 176)),
                        );
                    }
                });
            }
        });
        if let Some(error) = &snap.error {
            ui.horizontal_wrapped(|ui| {
                status_line(ui, error, true);
                if ui.button("重试音频输出").clicked() {
                    audio.retry();
                }
            });
        }
        let outputs = audio.output_devices();
        ui.horizontal_wrapped(|ui| {
            ui.strong("输出设备");
            let selected = audio.selected_output();
            if ui
                .selectable_label(selected.is_none(), "跟随系统默认")
                .clicked()
            {
                audio.set_output_device(None);
            }
            for device in outputs.devices {
                if ui
                    .selectable_label(selected.as_ref() == Some(&device.id), device.name)
                    .clicked()
                {
                    audio.set_output_device(Some(device.id));
                }
            }
        });
        if let Some(error) = outputs.error {
            status_line(ui, &error, true);
        }
        let quality = sc.audio_quality_snapshot();
        ui.horizontal_wrapped(|ui| {
            ui.strong("远端音质");
            ui.add_enabled_ui(quality.available && !quality.pending, |ui| {
                for kbps in [64, 128, 192, 256] {
                    if ui
                        .selectable_label(quality.quality.kbps == kbps, format!("{kbps} kbps"))
                        .clicked()
                    {
                        self.report_error(sc.set_audio_quality(Quality { kbps }));
                    }
                }
            });
        });
        if let Some(error) = quality.error {
            status_line(ui, &error, true);
        }
        if sc.microphone_available() {
            self.microphone_controls(ui, sc);
        }
    }

    fn microphone_controls(&mut self, ui: &mut egui::Ui, sc: &StreamControlHandle) {
        let microphone = sc.microphone();
        let mic = microphone.snapshot();
        ui.horizontal_wrapped(|ui| {
            let label = if mic.enabled {
                "关闭本机麦克风"
            } else {
                "开启本机麦克风"
            };
            if ui.button(label).clicked() {
                self.report_error(sc.set_microphone_enabled(!mic.enabled));
            }
            let status = if mic.pending {
                "等待远端确认"
            } else if mic.capturing {
                "正在采集"
            } else if mic.remote_active {
                "远端已连接"
            } else if mic.enabled {
                "等待连接"
            } else {
                "已关闭"
            };
            ui.label(format!("{status} {}", mic.device));
            if let Some(error) = &mic.error {
                status_line(ui, error, true);
                if ui.button("重试麦克风").clicked() {
                    microphone.retry();
                }
            }
        });
        let inputs = microphone.input_devices();
        ui.horizontal_wrapped(|ui| {
            ui.strong("输入设备");
            let selected = microphone.selected_input();
            if ui
                .selectable_label(selected.is_none(), "跟随系统默认")
                .clicked()
            {
                microphone.set_input_device(None);
            }
            for device in inputs.devices {
                if ui
                    .selectable_label(selected.as_ref() == Some(&device.id), device.name)
                    .clicked()
                {
                    microphone.set_input_device(Some(device.id));
                }
            }
            if ui.button("刷新设备").clicked() {
                self.report_error(microphone.refresh_input_devices());
            }
        });
        if let Some(error) = inputs.error {
            status_line(ui, &error, true);
        }
    }
}

/// Compute a crisp, encoder-friendly virtual display resolution that exactly matches the
/// current viewer canvas aspect ratio (eliminating black bars) while keeping total pixel
/// count in an efficient working band (at least 1440w/900h on smaller windows, capped at
/// 1920×1200 so software-encoded cloud VMs remain smooth).
pub(super) fn fit_virtual_resolution(canvas_w: f32, canvas_h: f32) -> RemoteDisplayMode {
    let w = canvas_w.max(320.0);
    let h = canvas_h.max(200.0);
    let aspect = (w / h).clamp(0.5, 4.0);
    let mut target_w = w;
    let mut target_h = h;

    // Upscale small windows proportionally so the remote desktop stays roomy while keeping
    // the exact viewport aspect ratio.
    const MIN_W: f32 = 1440.0;
    const MIN_H: f32 = 900.0;
    if target_w < MIN_W && target_h < MIN_H {
        let scale = (MIN_W / target_w).min(MIN_H / target_h);
        target_w *= scale;
        target_h *= scale;
    }

    // Cap proportionally within 1920×1200 for responsive encoding even on 5K/Retina displays.
    const MAX_W: f32 = 1920.0;
    const MAX_H: f32 = 1200.0;
    let down = (MAX_W / target_w).min(MAX_H / target_h);
    if down < 1.0 {
        target_w *= down;
        target_h *= down;
    }

    // Keep exact aspect and align to multiples of 4 for YUV420 H.264/HEVC encoders.
    let align4 = |v: f32| -> u32 { ((v / 4.0).round() as u32 * 4).clamp(640, 1920) };
    let width = align4(target_w);
    let height = (((width as f32 / aspect) / 4.0).round() as u32 * 4).clamp(480, 1200);
    RemoteDisplayMode { width, height }
}

fn status_line(ui: &mut egui::Ui, message: &str, error: bool) {
    if !message.is_empty() {
        let color = if error {
            theme::RED
        } else {
            ACCENT
        };
        ui.colored_label(color, message);
    }
}

pub(super) fn audio_diagnostic_status(audio: &AudioSnapshot, streaming: bool) -> String {
    if audio.receiving {
        format!("正在播放 · {}", audio.device)
    } else if streaming {
        "未收到远端音频流（远端无播放声卡或未开启音频输出）".into()
    } else {
        "等待远端音频流…".into()
    }
}

fn performance_overlay(
    ui: &mut egui::Ui,
    canvas: egui::Rect,
    frame: &CvPixelBuffer,
    perf: &crate::diagnostics::performance::PerformanceSnapshot,
    audio: &AudioSnapshot,
) {
    let rtt = perf
        .current_delay_ms
        .map_or_else(|| "—".into(), |ms| format!("{ms:.0} ms"));
    let (width, height) = perf
        .decoded_resolution
        .unwrap_or((frame.width, frame.height));
    egui::Area::new("macos_viewer_performance".into())
        .interactable(false)
        .constrain_to(canvas)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(canvas.left_bottom() + egui::vec2(12.0, -12.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme::VIEWER_SCRIM)
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.colored_label(
                        theme::GREEN,
                        format!(
                            "{} · {width}×{height} · {}",
                            perf.video_codec, perf.connection
                        ),
                    );
                    ui.label(format!(
                        "接收 {:.1} · 解码 {:.1} · 渲染 {:.1} FPS",
                        perf.receive_fps, perf.decode_fps, perf.render_fps
                    ));
                    ui.label(format!(
                        "解码 {:.1} ms · RTT {rtt}",
                        perf.decode_pipeline_delay_ms
                    ));
                    ui.label(format!(
                        "丢包 {:.2}% · {:.0} kbps",
                        perf.packet_loss_percent,
                        perf.bitrate_mbps * 1000.0
                    ));
                    ui.label(if audio.receiving {
                        format!("音频 · {}", audio.device)
                    } else {
                        "音频 · 未收到远端音频流".into()
                    });
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_keeps_one_centerline_with_long_titles_and_overflow() {
        let ctx = egui::Context::default();
        install_macos_fonts(&ctx);
        let primary = [
            HudChip::ghost(HudAction::Control, "控制中", false),
            HudChip::ghost(HudAction::Drawer(ViewerDrawer::Display), "显示", false),
            HudChip::ghost(HudAction::Drawer(ViewerDrawer::Audio), "声音", false),
            HudChip::ghost(HudAction::Drawer(ViewerDrawer::Files), "文件", false),
        ];
        let menu_items = [MenuItem {
            action: HudAction::Stats,
            label: "性能监控浮层",
            checked: false,
            enabled: true,
            disabled_tip: None,
            divider_before: false,
        }];
        let disconnect = HudChip {
            action: HudAction::Disconnect,
            label: "断开",
            tone: HudTone::Danger,
            dot: None,
            enabled: true,
            tooltip: None,
        };
        for width in [420.0, 640.0, 960.0, 1280.0] {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 540.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                hud_bar(
                    ui,
                    &HudBarState {
                        host: &"Very long host name 主机".repeat(12),
                        live: true,
                        mini: false,
                        fullscreen: false,
                        telemetry_chip: Some("1280×1024 · 30 fps"),
                        primary: &primary,
                        menu_items: &menu_items,
                        any_menu_active: false,
                        disconnect: &disconnect,
                    },
                );
                assert_eq!(ui.available_rect_before_wrap().top(), HUD_BAR_HEIGHT);
            });
            output.textures_delta.clear();
            let mut labels = Vec::new();
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    assert!(
                        (rect.center().y - HUD_BAR_HEIGHT * 0.5).abs() <= 1.5,
                        "{width}: {rect:?}"
                    );
                    assert!(
                        rect.left() >= HUD_TRAFFIC_LIGHT_INSET - 1.0 && rect.right() <= width,
                        "{width}: {rect:?}"
                    );
                    labels.push(rect);
                }
            }
            assert!(labels.len() >= 3);
        }
    }

    #[test]
    fn floating_drawer_does_not_shift_video_canvas_and_blocks_pointer_inside_popover() {
        let ctx = egui::Context::default();
        install_macos_fonts(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 760.0),
            )),
            ..Default::default()
        };
        let mut popover_rect = egui::Rect::NOTHING;
        let mut canvas_top = 0.0;
        let mut output = ctx.run_ui(raw, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let primary = [HudChip::ghost(
                HudAction::Drawer(ViewerDrawer::Display),
                "显示",
                true,
            )];
            let disconnect = HudChip {
                action: HudAction::Disconnect,
                label: "断开",
                tone: HudTone::Danger,
                dot: None,
                enabled: true,
                tooltip: None,
            };
            hud_bar(
                ui,
                &HudBarState {
                    host: "WIN-HOST",
                    live: true,
                    mini: false,
                    fullscreen: false,
                    telemetry_chip: Some("1280×1024 · 30 fps"),
                    primary: &primary,
                    menu_items: &[],
                    any_menu_active: false,
                    disconnect: &disconnect,
                },
            );
            let canvas = ui.available_rect_before_wrap();
            canvas_top = canvas.top();
            let (rect, closed) = hud_floating_drawer(ui.ctx(), canvas, ViewerDrawer::Display, |ui| {
                ui.label("分辨率 1280 × 1024");
                ui.add_space(120.0);
            });
            assert!(!closed);
            popover_rect = rect;
            // Canvas layout cursor must remain untouched by the floating popover.
            assert_eq!(ui.available_rect_before_wrap().top(), HUD_BAR_HEIGHT);
        });
        output.textures_delta.clear();
        assert_eq!(canvas_top, HUD_BAR_HEIGHT);
        assert!(popover_rect.top() >= HUD_BAR_HEIGHT);
        assert!(popover_rect.height() >= 120.0);

        let mut input = WindowInput::new(1);
        input.canvas = egui::Rect::from_min_max(
            egui::pos2(0.0, HUD_BAR_HEIGHT),
            egui::pos2(1280.0, 760.0),
        );
        input.overlay_block = Some(popover_rect);
        // Pointer inside floating popover must NOT pass through to remote desktop.
        input.pointer = Some(popover_rect.center());
        assert!(input.position().is_none());
        // Pointer on the remote desktop outside the popover works normally.
        input.pointer = Some(egui::pos2(120.0, 300.0));
        assert_eq!(input.position(), Some(egui::pos2(120.0, 300.0)));
    }

    #[test]
    fn fit_virtual_resolution_preserves_viewport_aspect_and_bounds() {
        for (cw, ch) in [
            (1728.0_f32, 978.0_f32),  // MacBook Pro 16" maximized window
            (1728.0, 1079.0),         // MacBook Pro 16" fullscreen
            (1920.0, 1042.0),         // External 1080p fullscreen
            (1080.0, 680.0),          // Smaller window -> upscaled cleanly
            (2560.0, 1400.0),         // Wide QHD/5K -> capped within 1920x1200
        ] {
            let mode = fit_virtual_resolution(cw, ch);
            assert_eq!(mode.width % 4, 0);
            assert_eq!(mode.height % 4, 0);
            assert!(mode.width <= 1920 && mode.height <= 1200);
            assert!(mode.width >= 1280 || mode.height >= 900);
            let want_aspect = cw / ch;
            let got_aspect = mode.width as f32 / mode.height as f32;
            assert!(
                (got_aspect - want_aspect).abs() < 0.015,
                "canvas {cw}x{ch} -> {}x{} (aspect {got_aspect:.4} vs {want_aspect:.4})",
                mode.width,
                mode.height
            );
        }
    }
}
