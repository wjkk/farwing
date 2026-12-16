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
    theme::{
        self, ACCENT, AMBER, COMPACT_HEIGHT, CONTROL_RADIUS, DANGER_FILL, LINE, MUTED, SELECTED,
        SIDEBAR, SURFACE, TEXT,
    },
};
use egui::{Align, FontId, RichText, Stroke, vec2};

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

struct HudButton {
    action: HudAction,
    label: &'static str,
    active: bool,
    enabled: bool,
    warning: bool,
}

impl HudButton {
    fn new(action: HudAction, label: &'static str, active: bool) -> Self {
        Self {
            action,
            label,
            active,
            enabled: true,
            warning: false,
        }
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        let font = FontId::proportional(theme::COMPACT_TEXT);
        let text = ui.painter().layout_no_wrap(self.label.into(), font, TEXT);
        text.size().x.ceil() + 18.0
    }

    fn draw(&self, ui: &mut egui::Ui) -> bool {
        let label = if self.action == HudAction::Disconnect {
            RichText::new(self.label).color(egui::Color32::WHITE).strong()
        } else if self.warning {
            RichText::new(self.label).color(AMBER)
        } else if self.active {
            RichText::new(self.label).color(TEXT).strong()
        } else {
            RichText::new(self.label).color(TEXT)
        };
        let mut button = egui::Button::new(label)
            .corner_radius(CONTROL_RADIUS)
            .min_size(vec2(self.width(ui), COMPACT_HEIGHT))
            .truncate();
        if self.action == HudAction::Disconnect {
            button = button.fill(DANGER_FILL).stroke(Stroke::NONE);
        } else if self.active {
            button = button
                .fill(SELECTED)
                .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.75)));
        } else {
            button = button.fill(egui::Color32::TRANSPARENT).stroke(Stroke::NONE);
        }
        let response = ui
            .add_enabled(self.enabled, button)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if self.action == HudAction::SecureAttention && !self.enabled {
            response.on_disabled_hover_text(tr(
                "被控未安装后台服务或输入驱动，无法发送 Ctrl+Alt+Del",
                "The host requires the background service or input driver",
            ));
            return false;
        }
        response.clicked()
    }
}

// Reserve the trailing actions first. Only complete buttons go on the row.
fn hud_row(
    ui: &mut egui::Ui,
    host: &str,
    live: bool,
    buttons: &[HudButton],
    disconnect: &HudButton,
) -> Option<HudAction> {
    let mut chosen = None;
    ui.spacing_mut().item_spacing.x = 5.0;
    let gap = ui.spacing().item_spacing.x;
    let available = ui.available_width();
    let mut remaining = available - disconnect.width(ui) - gap;
    let mut visible = buttons.len();
    for button in buttons {
        remaining -= button.width(ui) + gap;
    }
    let more = tr("更多", "More");
    if remaining < 90.0 && visible > 0 {
        remaining -= ui
            .painter()
            .layout_no_wrap(more.into(), FontId::proportional(theme::COMPACT_TEXT), TEXT)
            .size()
            .x
            .ceil()
            + 24.0
            + gap;
        while visible > 0 && remaining < 90.0 {
            visible -= 1;
            remaining += buttons[visible].width(ui) + gap;
        }
    }
    ui.allocate_ui_with_layout(
        vec2(available, COMPACT_HEIGHT),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            ui.set_height(COMPACT_HEIGHT);
            if disconnect.draw(ui) {
                chosen = Some(disconnect.action);
            }
            if visible < buttons.len() {
                ui.menu_button(more, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 70.0).max(COMPACT_HEIGHT))
                        .show(ui, |ui| {
                            for item in &buttons[visible..] {
                                if item.draw(ui) {
                                    chosen = Some(item.action);
                                    ui.close();
                                }
                            }
                        });
                });
            }
            for button in buttons[..visible].iter().rev() {
                if button.draw(ui) {
                    chosen = Some(button.action);
                }
            }
            if ui.available_width() > 24.0 {
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(12.0, COMPACT_HEIGHT), egui::Sense::hover());
                    controls::status_dot(
                        ui.painter(),
                        dot.center(),
                        3.5,
                        if live { theme::GREEN } else { AMBER },
                        live,
                    );
                    ui.add(egui::Label::new(RichText::new(host).strong().color(TEXT)).truncate())
                        .on_hover_text(host);
                });
            }
        },
    );
    chosen
}

fn hud_panel(
    ui: &mut egui::Ui,
    fill: egui::Color32,
    margin: egui::Margin,
    content: impl FnOnce(&mut egui::Ui),
) {
    let panel = egui::Frame::NONE
        .fill(fill)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            controls::configure(ui.style_mut(), COMPACT_HEIGHT);
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            content(ui);
        });
    let rect = panel.response.rect;
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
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
        }
        self.poll_clipboard();
        let streaming = frame.is_some() && error_msg.is_none();
        self.maybe_auto_enable_control(streaming);
        let controlling = self.sync_control_state();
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
        let perf = perf
            .filter(|_| self.hud_expanded || self.perf_overlay_open)
            .map(|monitor| monitor.snapshot());
        let audio = sc.map(|sc| sc.audio().snapshot());
        let host = if host_name.is_empty() {
            self.target.display_label()
        } else {
            host_name
        };
        use HudAction::*;
        let mini = self.mini_restore.is_some();
        let mut buttons = Vec::new();
        if !mini {
            if let (Some(sc), Some(audio)) = (sc, audio.as_ref()) {
                let drawer = |kind, label| HudButton::new(Drawer(kind), label, self.drawer == kind);
                buttons.push(drawer(ViewerDrawer::Display, tr("显示/画质", "Display")));
                let muted = sc.audio().settings().muted;
                let mut audio_button = drawer(
                    ViewerDrawer::Audio,
                    if muted {
                        tr("声音 (静音)", "Audio (muted)")
                    } else {
                        tr("声音", "Audio")
                    },
                );
                audio_button.warning = !muted && streaming && !audio.receiving;
                buttons.push(audio_button);
                buttons.push(HudButton::new(
                    Control,
                    if controlling {
                        tr("控制中", "Controlling")
                    } else {
                        tr("仅观看", "View only")
                    },
                    controlling,
                ));
                if sc.annotation_snapshot().supported || sc.peer_supports(feature::ANNOTATION) {
                    buttons.push(drawer(ViewerDrawer::Annotation, tr("批注", "Annotate")));
                }
                buttons.push(drawer(ViewerDrawer::Files, tr("文件", "Files")));
                buttons.push(drawer(ViewerDrawer::Ports, tr("端口", "Ports")));
                buttons.push(drawer(ViewerDrawer::Clipboard, tr("剪贴板", "Clipboard")));
                buttons.push(HudButton::new(
                    Stats,
                    tr("性能", "Stats"),
                    self.perf_overlay_open,
                ));
                buttons.push(HudButton::new(
                    Relative,
                    tr("相对鼠标", "Relative mouse"),
                    self.relative_mouse,
                ));
                if windows {
                    let busy = self.unlock_in_progress.load(Ordering::Acquire);
                    let label = if busy {
                        tr("解锁中…", "Unlocking…")
                    } else {
                        tr("一键解锁", "Unlock")
                    };
                    buttons.push(HudButton {
                        enabled: !busy,
                        ..HudButton::new(Unlock, label, false)
                    });
                    let password = if saved_cred.is_some() {
                        tr("锁屏密码(已存)", "Password (saved)")
                    } else {
                        tr("锁屏密码", "Password")
                    };
                    buttons.push(drawer(ViewerDrawer::Unlock, password));
                    buttons.push(HudButton {
                        enabled: sc.peer_supports(feature::INPUT_SAS),
                        ..HudButton::new(SecureAttention, "Ctrl+Alt+Del", false)
                    });
                }
            }
            buttons.push(HudButton::new(
                Details,
                if self.hud_expanded {
                    tr("精简", "Compact")
                } else {
                    tr("详情", "Details")
                },
                self.hud_expanded,
            ));
            buttons.push(HudButton::new(
                Fullscreen,
                tr("全屏", "Full screen"),
                win.fullscreen().is_some(),
            ));
        }
        buttons.push(HudButton::new(Mini, tr("迷你置顶", "Mini"), mini));
        let disconnect = HudButton::new(
            Disconnect,
            if embedded && !mini {
                tr("断开并返回", "Disconnect and return")
            } else {
                tr("断开", "Disconnect")
            },
            false,
        );
        let spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        hud_panel(ui, SIDEBAR, egui::Margin::symmetric(10, 5), |ui| {
            match hud_row(ui, &host, streaming, &buttons, &disconnect) {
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
            if let Some(notice) = hud_notice {
                ui.add(egui::Label::new(RichText::new(&notice).small().color(AMBER)).truncate())
                    .on_hover_text(notice);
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
                ui.add(egui::Label::new(RichText::new(&telemetry).small().color(MUTED)).truncate())
                    .on_hover_text(telemetry);
            }
        });

        if self.drawer != ViewerDrawer::None
            && let (Some(sc), Some(snap), Some(audio)) = (sc, &snap, &audio)
        {
            hud_panel(ui, SURFACE, egui::Margin::symmetric(12, 8), |ui| {
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height() * 0.55)
                    .id_salt(self.drawer)
                    .show(ui, |ui| match self.drawer {
                        ViewerDrawer::Display => self.display_drawer(ui, sc, snap),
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
            });
        }
        ui.spacing_mut().item_spacing.y = spacing;
        // Metal and input share the measured inset including telemetry and the drawer.
        let canvas = ui.available_rect_before_wrap();
        self.top_inset_px = (canvas.top() * ui.ctx().pixels_per_point()).ceil();
        if let Some(sc) = sc {
            let rect = canvas_rect(win, frame, self.top_inset_px);
            self.input.overlay(ui, sc, screen, rect);
        } else {
            self.input.canvas = egui::Rect::NOTHING;
        }
        if self.perf_overlay_open
            && let (Some(perf), Some(audio), Some(pb)) = (&perf, &audio, &frame)
        {
            performance_overlay(ui, self.input.canvas, pb, perf, audio);
        }

        // Center status/error banner when no video frame has arrived yet
        if frame.is_none() || error_msg.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.36).max(32.0));
                        if let Some(err) = &error_msg {
                            ui.label(egui::RichText::new(err).size(16.0).color(theme::RED));
                            ui.add_space(16.0);
                            ui.horizontal(|ui| {
                                ui.add_space(((ui.available_width() - 220.0) * 0.5).max(0.0));
                                if ui.button(tr("重试连接", "Retry")).clicked() {
                                    want_retry = true;
                                }
                                ui.add_space(8.0);
                                let back_label = if embedded {
                                    tr("返回主界面", "Back to Connect")
                                } else {
                                    tr("关闭窗口", "Close window")
                                };
                                if ui.button(back_label).clicked() {
                                    want_disconnect = true;
                                }
                            });
                        } else {
                            ui.label(
                                egui::RichText::new(if status_line.is_empty() {
                                    tr("等待首帧画面…", "Waiting for video…")
                                } else {
                                    &status_line
                                })
                                .size(16.0)
                                .color(MUTED),
                            );
                        }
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
    ) {
        let selected = snap.remote_display.map(|d| d.screen_id);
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
        if let Some(screen) = snap
            .screens
            .iter()
            .find(|screen| Some(screen.id) == selected)
        {
            if snap.display_settings_supported {
                self.resolution_controls(ui, sc, snap, screen);
            }
            let screen_id = screen.id;
            if snap.topology_support.create || screen.display.kind == DisplayKind::Virtual {
                ui.horizontal_wrapped(|ui| {
                    if snap.topology_support.create && ui.button("新增虚拟屏").clicked() {
                        self.report_error(sc.apply_display_topology(
                            screen_id,
                            DisplayTopologyAction::Create {
                                width: 1920,
                                height: 1080,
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
            ui.checkbox(&mut self.swap_cmd_ctrl, tr("Cmd ↔ Ctrl 智能映射 (连 Windows)", "Swap Cmd / Ctrl (Windows)"));
            ui.checkbox(&mut self.invert_scroll, "反转滚轮方向");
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
    ) {
        let display = &screen.display;
        let mut resolution = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "分辨率 {} · DPI {}%",
                display.current.label(),
                display.current_dpi
            ));
            if ui.button("跟随本机比例").clicked() {
                resolution = Some(DisplayResolution::FollowLocal {
                    width: snap.local_display.width,
                    height: snap.local_display.height,
                });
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
        if resolution.is_some() {
            self.report_error(sc.apply_display_change(
                screen.id,
                DisplayChangeRequest {
                    resolution,
                    dpi: None,
                },
            ));
        }
        if snap.dpi_settings_supported && !display.dpis.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.strong("DPI");
                for &dpi in &display.dpis {
                    if ui
                        .selectable_label(dpi == display.current_dpi, format!("{dpi}%"))
                        .clicked()
                    {
                        self.report_error(sc.apply_display_change(
                            screen.id,
                            DisplayChangeRequest {
                                resolution: None,
                                dpi: Some(dpi),
                            },
                        ));
                    }
                }
            });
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
        let buttons = [
            "显示/画质",
            "Audio (muted)",
            "Controlling",
            "Annotate",
            "Files",
            "Ports",
            "Clipboard",
            "相对鼠标",
            "Ctrl+Alt+Del",
            "Details",
            "Full screen",
            "Mini",
        ]
        .map(|label| HudButton::new(HudAction::Details, label, false));
        let disconnect = HudButton::new(HudAction::Disconnect, "Disconnect and return", false);
        for width in [360.0, 480.0, 820.0, 1080.0, 1440.0] {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 540.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                hud_panel(ui, SIDEBAR, egui::Margin::symmetric(10, 5), |ui| {
                    hud_row(
                        ui,
                        &"Very long host name 主机".repeat(20),
                        true,
                        &buttons,
                        &disconnect,
                    );
                });
                assert_eq!(ui.available_rect_before_wrap().top(), COMPACT_HEIGHT + 10.0);
            });
            output.textures_delta.clear();
            let mut labels = Vec::new();
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    assert!((rect.center().y - 18.0).abs() <= 1.0, "{width}: {rect:?}");
                    assert!(
                        rect.left() >= 0.0 && rect.right() <= width,
                        "{width}: {rect:?}"
                    );
                    assert!(
                        labels.iter().all(|previous| !rect.intersects(*previous)),
                        "{width}: {rect:?}"
                    );
                    labels.push(rect);
                }
            }
            assert!(labels.len() >= 3);
        }
    }
}
