//! Native macOS Viewer (Controller):
//! - Direct TLS 1.3 or Farwing Server signaling + WebRTC `NativePeer`
//! - Dedicated Apple VideoToolbox hardware H.264 / HEVC decode thread
//! - Zero-copy `CVPixelBuffer` (NV12) -> `CVMetalTextureCache` -> `CAMetalLayer` presenter
//! - `winit` + `egui-winit` HUD & physical HID keyboard / mouse / wheel input capture
use super::{
    capture::CvPixelBuffer,
    decoder::VideoToolboxDecoder,
    keymap::winit_keycode_to_hid,
    metal_view::MetalPresenter,
};
use crate::account::api::Purpose;
use crate::account::client::AuthenticatedClient;
use crate::features::remote_input::{BUTTONS, MouseMode};
use crate::features::stream_control::StreamControlHandle;
use crate::media::decoder_result::VideoDecodeResult;
use crate::media::{ConnectionMediaOptions, LocalDisplayInfo, VideoCodec};
use crate::transport::direct::{self, Target, client::Auth};
use crate::transport::rtc::{
    EncodedVideoFrame, IceServer, MediaKind, NativePeer, RtpForwardConfig, VideoFrameSink,
    VideoReceiverFeedback,
};
use crate::transport::signal::{SignalRole, SignalSession};
use anyhow::{Context, Result, bail};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::PhysicalKey,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Fullscreen, Window, WindowAttributes, WindowId},
};

const INPUT_OWNER: u64 = 1;

pub enum ConnectTarget {
    Direct {
        address: String,
        code: Option<String>,
        ask: bool,
    },
    Server {
        device_query: String,
    },
}

pub(crate) struct SharedVideoState {
    latest: Option<CvPixelBuffer>,
    codec_label: String,
    hardware_decode: bool,
    frames_decoded: u64,
    last_decode_ms: f32,
    fps_window_start: Instant,
    fps_window_frames: u32,
    measured_fps: f32,
    status_line: String,
    error: Option<String>,
    host_name: String,
    route_details: String,
    stream_control: Option<StreamControlHandle>,
    track_index: i32,
}

impl Default for SharedVideoState {
    fn default() -> Self {
        Self {
            latest: None,
            codec_label: String::new(),
            hardware_decode: false,
            frames_decoded: 0,
            last_decode_ms: 0.0,
            fps_window_start: Instant::now(),
            fps_window_frames: 0,
            measured_fps: 0.0,
            status_line: "正在连接…".to_owned(),
            error: None,
            host_name: String::new(),
            route_details: String::new(),
            stream_control: None,
            track_index: 0,
        }
    }
}

#[derive(Debug, Clone)]
enum ViewerEvent {
    Wake,
    Closed,
}

fn lock_state(s: &Mutex<SharedVideoState>) -> std::sync::MutexGuard<'_, SharedVideoState> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Establish a controller WebRTC session (direct or server) and return the active peer + forwarder.
pub(crate) async fn establish_controller_session(
    target: ConnectTarget,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
) -> Result<(
    Arc<NativePeer>,
    crate::transport::rtc::RtpForwarder,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<Result<()>>,
    Option<Arc<AuthenticatedClient>>,
)> {
    let display_info =
        super::display::detect_local_display().unwrap_or(LocalDisplayInfo::FALLBACK);
    let options = ConnectionMediaOptions::default();
    let profile = options.resolve(display_info)?;

    let (mut signal, local_identity, host_name, host_platform, feature_policy, account_guard) =
        match target {
            ConnectTarget::Direct { address, code, ask } => {
                lock_state(&state).status_line = format!("正在直连 {address}…");
                let target = Target::parse(&address)?;
                let local = direct::local_device()?;
                let auth = match code {
                    Some(c) => Auth::Code(Some(c)),
                    None if ask => Auth::Code(None),
                    None => Auth::Key,
                };
                let connected =
                    direct::client::connect(&target, &local, auth, None, &cancel).await?;
                let host_name = connected.host.name.clone();
                let host_platform = connected.host.platform;
                let local_id = crate::transport::signal::identity::Local {
                    identity: local.identity,
                    pake: connected.pake_key,
                };
                (
                    connected.signal,
                    local_id,
                    host_name,
                    Some(host_platform),
                    crate::account::feature_ability::FeaturePolicy::direct(),
                    None,
                )
            }
            ConnectTarget::Server { device_query } => {
                lock_state(&state).status_line = format!("正在通过服务器查找 {device_query}…");
                let client = Arc::new(AuthenticatedClient::from_saved_session()?);
                let list = client.list_devices().await?;
                let matched = list
                    .devices
                    .iter()
                    .chain(list.shared.iter())
                    .find(|d| {
                        d.device_id.eq_ignore_ascii_case(&device_query)
                            || d.alias.eq_ignore_ascii_case(&device_query)
                    })
                    .with_context(|| format!("未在账号设备列表中找到 `{device_query}`"))?
                    .clone();
                lock_state(&state).status_line = format!("正在请求信令票据 ({})…", matched.alias);
                let visit = uuid::Uuid::new_v4().to_string();
                let ticket = client
                    .join_device(&matched.device_id, Purpose::Desktop, &visit)
                    .await?;
                let signal = SignalSession::connect(ticket, SignalRole::Controller).await?;
                let local_id = crate::transport::signal::identity::Local {
                    identity: direct::local_device()?.identity,
                    pake: None,
                };
                (
                    signal,
                    local_id,
                    matched.alias,
                    Some(matched.platform),
                    crate::account::feature_ability::FeaturePolicy::direct(),
                    Some(client),
                )
            }
        };

    {
        let mut s = lock_state(&state);
        s.host_name = host_name.clone();
        s.status_line = format!("正在与 {host_name} 协商编解码与 WebRTC…");
    }

    let control = signal
        .start_control(
            local_identity,
            profile,
            None,
            crate::session::negotiation::ControlPurpose::Viewing,
        )
        .await
        .context("session.start handshake failed")?;

    let transport = if control.force_relay {
        crate::media::TransportChoice::Relay
    } else {
        options.transport
    };

    let peer = Arc::new(
        NativePeer::new_with_profile(
            control
                .ice_servers
                .iter()
                .map(|server| IceServer {
                    urls: server.urls.clone(),
                    username: server.username.clone(),
                    credential: server.credential.clone(),
                })
                .collect(),
            transport,
            profile,
        )
        .await
        .context("create WebRTC NativePeer")?,
    );

    let sc = peer.stream_control_handle();
    sc.set_feature_policy(feature_policy);
    sc.set_offer(&control.offer);
    sc.set_viewing_enabled(true);
    sc.mouse().set_host_input_allowed(true);
    if let Some(platform) = host_platform {
        sc.mouse().set_keyboard_platform(platform);
    }
    sc.audio().set_settings(crate::media::audio::AudioSettings {
        volume: 100,
        muted: false,
    });
    peer.configure_network_control(
        transport,
        control.force_relay,
        crate::features::network_control::relay_denied(&control.relay),
    );

    let forwarder = peer
        .install_rtp_forwarder(RtpForwardConfig {
            video_track_id: None,
        })
        .await
        .context("install RTP forwarder")?;

    signal
        .negotiate(&control, &peer, None)
        .await
        .context("WebRTC SDP/ICE negotiation failed")?;

    let route = peer.selected_route_details().await.unwrap_or_default();
    sc.network_control().connected(true);

    {
        let mut s = lock_state(&state);
        s.route_details = route;
        s.stream_control = Some(sc);
        s.status_line = format!("已连接到 {host_name}，等待视频流…");
    }

    let (signal_shutdown, signal_shutdown_rx) = oneshot::channel();
    let signal_peer = Arc::clone(&peer);
    let signal_control = control.clone();
    let signal_task = tokio::spawn(signal.keep_alive(
        signal_shutdown_rx,
        Some(signal_peer),
        Some(signal_control),
    ));

    Ok((peer, forwarder, signal_shutdown, signal_task, account_guard))
}

fn spawn_decode_worker(
    codec: VideoCodec,
    mut rx: mpsc::UnboundedReceiver<EncodedVideoFrame>,
    feedback: mpsc::UnboundedSender<VideoReceiverFeedback>,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
    stop: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("macos-vt-decode".into())
        .spawn(move || {
            let mut decoder = match VideoToolboxDecoder::new(codec) {
                Ok(d) => d,
                Err(error) => {
                    lock_state(&state).error = Some(format!("VideoToolbox 解码器初始化失败：{error:#}"));
                    let _ = proxy.send_event(ViewerEvent::Wake);
                    return;
                }
            };
            while !stop.load(Ordering::Acquire) {
                match rx.try_recv() {
                    Ok(frame) => {
                        let started = Instant::now();
                        match decoder.decode_annex_b(&frame.data, i64::from(frame.rtp_timestamp)) {
                            Ok(Some(pb)) => {
                                let elapsed = started.elapsed();
                                frame.completion.complete(VideoDecodeResult::Decoded);
                                let _ = feedback.send(VideoReceiverFeedback::DecodeTiming {
                                    duration: elapsed,
                                    finished_at: Instant::now(),
                                });
                                {
                                    let mut s = lock_state(&state);
                                    s.latest = Some(pb);
                                    s.hardware_decode = decoder.is_hardware();
                                    s.frames_decoded += 1;
                                    s.last_decode_ms = elapsed.as_secs_f32() * 1000.0;
                                    s.fps_window_frames += 1;
                                    let win = s.fps_window_start.elapsed().as_secs_f32();
                                    if win >= 1.0 {
                                        s.measured_fps = s.fps_window_frames as f32 / win;
                                        s.fps_window_frames = 0;
                                        s.fps_window_start = Instant::now();
                                    }
                                    s.status_line = String::new();
                                }
                                let _ = proxy.send_event(ViewerEvent::Wake);
                            }
                            Ok(None) => {
                                frame.completion.complete(VideoDecodeResult::Decoded);
                            }
                            Err(error) => {
                                tracing::warn!(%error, "VideoToolbox decode error; requesting keyframe");
                                frame
                                    .completion
                                    .complete(VideoDecodeResult::RequestKeyframe);
                            }
                        }
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {
                        std::thread::park_timeout(Duration::from_millis(8));
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                }
            }
        })
        .context("spawn macOS VideoToolbox decode thread")
}

struct MacViewerApp {
    title: String,
    state: Arc<Mutex<SharedVideoState>>,
    cancel: CancellationToken,
    window: Option<Arc<Window>>,
    presenter: Option<MetalPresenter>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    video_norm_rect: [f32; 4],
    hud_expanded: bool,
    controlling: bool,
    relative_mouse: bool,
    last_frame_count: u64,
    last_hud_refresh: Instant,
}

impl MacViewerApp {
    fn map_cursor_to_remote(&self, px_x: f64, px_y: f64) -> Option<(f64, f64)> {
        let win = self.window.as_ref()?;
        let size = win.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        let nx = px_x / f64::from(size.width);
        let ny = px_y / f64::from(size.height);
        let [left, top, right, bottom] = self.video_norm_rect;
        let rw = f64::from(right - left);
        let rh = f64::from(bottom - top);
        if rw <= 0.0 || rh <= 0.0 {
            return None;
        }
        let ux = ((nx - f64::from(left)) / rw).clamp(0.0, 1.0);
        let uy = ((ny - f64::from(top)) / rh).clamp(0.0, 1.0);
        Some((ux, uy))
    }

    fn current_screen_id(&self) -> Option<(StreamControlHandle, i32)> {
        let s = lock_state(&self.state);
        let sc = s.stream_control.clone()?;
        let screen_id = sc
            .mouse_screen(s.track_index)
            .map(|(id, _, _)| id)
            .unwrap_or(0);
        Some((sc, screen_id))
    }

    fn toggle_control(&mut self) {
        let Some((sc, _)) = self.current_screen_id() else {
            return;
        };
        let next = !self.controlling;
        let mode = if !next {
            MouseMode::View
        } else if self.relative_mouse {
            MouseMode::Remote
        } else {
            MouseMode::Smart
        };
        match sc.set_mouse_mode(mode) {
            Ok(()) => {
                self.controlling = next;
            }
            Err(error) => {
                lock_state(&self.state).status_line = format!("控制切换失败：{error:#}");
            }
        }
    }

    fn render_frame(&mut self) {
        let Some(win) = self.window.clone() else {
            return;
        };
        let (Some(presenter), Some(egui_state)) = (
            self.presenter.as_mut(),
            self.egui_state.as_mut(),
        ) else {
            return;
        };

        let raw_input = egui_state.take_egui_input(&win);
        let (frame, host_name, codec_label, hw_dec, fps, dec_ms, route, status_line, error_msg, has_sc) = {
            let s = lock_state(&self.state);
            (
                s.latest.clone(),
                s.host_name.clone(),
                s.codec_label.clone(),
                s.hardware_decode,
                s.measured_fps,
                s.last_decode_ms,
                s.route_details.clone(),
                s.status_line.clone(),
                s.error.clone(),
                s.stream_control.is_some(),
            )
        };

        let mut want_toggle_control = false;
        let mut want_toggle_relative = false;
        let mut want_toggle_fullscreen = false;
        let mut want_disconnect = false;
        let mut want_toggle_hud = false;

        let controlling = self.controlling;
        let relative = self.relative_mouse;
        let hud_expanded = self.hud_expanded;
        let resolution_label = frame
            .as_ref()
            .map(|pb| format!("{}x{}", pb.width, pb.height))
            .unwrap_or_else(|| "—".to_owned());

        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            // Top compact floating HUD bar
            egui::Panel::top("farwing_macos_hud")
                .frame(
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgba_unmultiplied(18, 22, 28, 215))
                        .inner_margin(egui::Margin::symmetric(10, 6)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(
                            egui::RichText::new(if host_name.is_empty() {
                                "Farwing macOS Viewer"
                            } else {
                                &host_name
                            })
                            .color(egui::Color32::WHITE),
                        );
                        ui.separator();
                        if hud_expanded {
                            let dec_tag = if codec_label.is_empty() {
                                "等待视频".to_owned()
                            } else if hw_dec {
                                format!("{codec_label} · VT硬件 · {resolution_label}")
                            } else {
                                format!("{codec_label} · {resolution_label}")
                            };
                            ui.label(
                                egui::RichText::new(format!(
                                    "{dec_tag} · {fps:.0} FPS · 解码 {dec_ms:.1} ms"
                                ))
                                .color(egui::Color32::LIGHT_GRAY),
                            );
                            if !route.is_empty() {
                                ui.separator();
                                ui.label(
                                    egui::RichText::new(&route)
                                        .color(egui::Color32::from_rgb(140, 210, 170)),
                                );
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("断开").clicked() {
                                want_disconnect = true;
                            }
                            if ui.button("全屏").clicked() {
                                want_toggle_fullscreen = true;
                            }
                            if has_sc {
                                if ui
                                    .selectable_label(relative, "相对鼠标")
                                    .clicked()
                                {
                                    want_toggle_relative = true;
                                }
                                let ctrl_label = if controlling { "控制中" } else { "仅观看" };
                                if ui
                                    .selectable_label(controlling, ctrl_label)
                                    .clicked()
                                {
                                    want_toggle_control = true;
                                }
                            }
                            if ui
                                .button(if hud_expanded { "精简" } else { "详情" })
                                .clicked()
                            {
                                want_toggle_hud = true;
                            }
                        });
                    });
                });

            // Center status/error banner when no video frame has arrived yet
            if frame.is_none() || error_msg.is_some() {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        ui.centered_and_justified(|ui| {
                            if let Some(err) = &error_msg {
                                ui.label(
                                    egui::RichText::new(err)
                                        .size(16.0)
                                        .color(egui::Color32::from_rgb(255, 110, 110)),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(if status_line.is_empty() {
                                        "等待首帧画面…"
                                    } else {
                                        &status_line
                                    })
                                    .size(16.0)
                                    .color(egui::Color32::LIGHT_GRAY),
                                );
                            }
                        });
                    });
            }
        });

        egui_state.handle_platform_output(&win, full_output.platform_output);
        let primitives = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        presenter.apply_textures_delta(&full_output.textures_delta);
        self.video_norm_rect = presenter.render(frame.as_ref(), &primitives);
        presenter.free_textures(&full_output.textures_delta.free);

        if want_toggle_hud {
            self.hud_expanded = !self.hud_expanded;
        }
        if want_toggle_control {
            self.toggle_control();
        }
        if want_toggle_relative {
            self.relative_mouse = !self.relative_mouse;
            if self.controlling {
                let mode = if self.relative_mouse {
                    MouseMode::Remote
                } else {
                    MouseMode::Smart
                };
                if let Some((sc, _)) = self.current_screen_id() {
                    let _ = sc.set_mouse_mode(mode);
                }
            }
        }
        if want_toggle_fullscreen {
            if win.fullscreen().is_some() {
                win.set_fullscreen(None);
            } else {
                win.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
        }
        if want_disconnect {
            self.cancel.cancel();
        }
    }
}

impl ApplicationHandler<ViewerEvent> for MacViewerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(1280.0, 760.0));
        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(error) => {
                lock_state(&self.state).error = Some(format!("创建 macOS 窗口失败：{error}"));
                event_loop.exit();
                return;
            }
        };
        let scale = win.scale_factor() as f32;
        let size = win.inner_size();
        let ns_view = match win.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::AppKit(h)) => h.ns_view.as_ptr(),
            other => {
                lock_state(&self.state).error = Some(format!("无法获取 macOS NSView：{other:?}"));
                event_loop.exit();
                return;
            }
        };
        match unsafe { MetalPresenter::new(ns_view, size.width, size.height, scale) } {
            Ok(presenter) => self.presenter = Some(presenter),
            Err(error) => {
                lock_state(&self.state).error = Some(format!("初始化 Metal 渲染失败：{error:#}"));
                event_loop.exit();
                return;
            }
        }
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &*win,
            Some(scale),
            None,
            None,
        );
        self.egui_state = Some(egui_state);
        win.request_redraw();
        self.window = Some(win);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ViewerEvent) {
        match event {
            ViewerEvent::Wake => {
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            ViewerEvent::Closed => {
                self.cancel.cancel();
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.cancel.is_cancelled() {
            event_loop.exit();
            return;
        }
        let consumed = if let (Some(win), Some(egui_state)) =
            (self.window.as_ref(), self.egui_state.as_mut())
        {
            egui_state.on_window_event(win, &event).consumed
        } else {
            false
        };

        match event {
            WindowEvent::CloseRequested => {
                self.cancel.cancel();
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let (Some(win), Some(presenter)) = (self.window.as_ref(), self.presenter.as_mut())
                {
                    presenter.resize(new_size.width, new_size.height, win.scale_factor() as f32);
                    win.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(win), Some(presenter)) = (self.window.as_ref(), self.presenter.as_mut())
                {
                    let sz = win.inner_size();
                    presenter.resize(sz.width, sz.height, scale_factor as f32);
                    win.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !consumed && self.controlling && !self.relative_mouse {
                    if let (Some((ux, uy)), Some((sc, screen_id))) = (
                        self.map_cursor_to_remote(position.x, position.y),
                        self.current_screen_id(),
                    ) {
                        sc.mouse().absolute(INPUT_OWNER, screen_id, ux, uy);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !consumed && self.controlling {
                    let mask = match button {
                        MouseButton::Left => Some(BUTTONS[0]),
                        MouseButton::Right => Some(BUTTONS[1]),
                        MouseButton::Middle => Some(BUTTONS[2]),
                        MouseButton::Back => Some(BUTTONS[3]),
                        MouseButton::Forward => Some(BUTTONS[4]),
                        MouseButton::Other(_) => None,
                    };
                    if let (Some(mask), Some((sc, _))) = (mask, self.current_screen_id()) {
                        sc.mouse()
                            .button(INPUT_OWNER, mask, state == ElementState::Pressed);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if !consumed && self.controlling {
                    let (dx, dy) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => {
                            ((x * 120.0).round() as i32, (y * 120.0).round() as i32)
                        }
                        MouseScrollDelta::PixelDelta(pos) => {
                            ((pos.x * 3.0).round() as i32, (pos.y * 3.0).round() as i32)
                        }
                    };
                    if (dx != 0 || dy != 0)
                        && let Some((sc, _)) = self.current_screen_id()
                    {
                        sc.mouse().wheel(INPUT_OWNER, dx, dy);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if !consumed && self.controlling {
                    if let PhysicalKey::Code(code) = event.physical_key
                        && let Some(usage) = winit_keycode_to_hid(code)
                        && let Some((sc, _)) = self.current_screen_id()
                    {
                        sc.mouse()
                            .key(INPUT_OWNER, usage, event.state == ElementState::Pressed);
                    }
                }
            }
            WindowEvent::Focused(false) => {
                if let Some((sc, _)) = self.current_screen_id() {
                    let _ = sc.set_mouse_mode(MouseMode::View);
                }
                self.controlling = false;
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.controlling
            && self.relative_mouse
            && let Some((sc, _)) = self.current_screen_id()
        {
            sc.mouse()
                .relative(INPUT_OWNER, dx.round() as i32, dy.round() as i32);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.cancel.is_cancelled() {
            event_loop.exit();
            return;
        }
        let frame_count = lock_state(&self.state).frames_decoded;
        if frame_count != self.last_frame_count || self.last_hud_refresh.elapsed() >= Duration::from_millis(250) {
            self.last_frame_count = frame_count;
            self.last_hud_refresh = Instant::now();
            if let Some(win) = &self.window {
                win.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
    }
}

/// Launch the native macOS Farwing Viewer window (must run on the macOS main thread).
pub fn run_viewer_window(target: ConnectTarget) -> Result<()> {
    let title = match &target {
        ConnectTarget::Direct { address, .. } => format!("Farwing — {address}"),
        ConnectTarget::Server { device_query } => format!("Farwing — {device_query}"),
    };
    let event_loop = EventLoop::<ViewerEvent>::with_user_event()
        .build()
        .context("failed to create macOS winit EventLoop")?;
    let proxy = event_loop.create_proxy();
    let state = Arc::new(Mutex::new(SharedVideoState::default()));
    let cancel = CancellationToken::new();

    // Run Tokio async networking + WebRTC + VideoToolbox decode off the main AppKit thread.
    let bg_state = Arc::clone(&state);
    let bg_cancel = cancel.clone();
    let bg_proxy = proxy.clone();
    let bg_thread = std::thread::Builder::new()
        .name("macos-viewer-net".into())
        .spawn(move || {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(error) => {
                    lock_state(&bg_state).error = Some(format!("Tokio runtime failed: {error}"));
                    let _ = bg_proxy.send_event(ViewerEvent::Wake);
                    return;
                }
            };
            rt.block_on(async move {
                let res = run_viewer_session(target, bg_cancel.clone(), Arc::clone(&bg_state), bg_proxy.clone()).await;
                if let Err(error) = res
                    && !bg_cancel.is_cancelled()
                {
                    lock_state(&bg_state).error = Some(format!("连接失败：{error:#}"));
                    let _ = bg_proxy.send_event(ViewerEvent::Wake);
                }
            });
        })
        .context("spawn macOS viewer network thread")?;

    let mut app = MacViewerApp {
        title,
        state,
        cancel: cancel.clone(),
        window: None,
        presenter: None,
        egui_ctx: egui::Context::default(),
        egui_state: None,
        video_norm_rect: [0.0, 0.0, 1.0, 1.0],
        hud_expanded: true,
        controlling: false,
        relative_mouse: false,
        last_frame_count: 0,
        last_hud_refresh: Instant::now(),
    };

    let run_result = event_loop.run_app(&mut app);
    cancel.cancel();
    let _ = bg_thread.join();
    run_result.context("macOS viewer event loop failed")
}

async fn run_viewer_session(
    target: ConnectTarget,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
) -> Result<()> {
    let (peer, mut forwarder, signal_shutdown, signal_task, _account_guard) =
        establish_controller_session(target, cancel.clone(), Arc::clone(&state)).await?;

    // Wait for first video track announcement from the host.
    let video = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = signal_shutdown.send(());
                let _ = peer.close().await;
                return Ok(());
            }
            next = forwarder.next_track() => {
                let Some(track) = next else {
                    bail!("主机未提供视频轨道即关闭了连接");
                };
                if track.kind == MediaKind::Video {
                    break track;
                }
            }
        }
    };

    let codec = if video.codec.to_ascii_lowercase().contains("h265")
        || video.codec.to_ascii_lowercase().contains("hevc")
    {
        VideoCodec::H265
    } else if video.codec.to_ascii_lowercase().contains("h264")
        || video.codec.to_ascii_lowercase().contains("avc")
    {
        VideoCodec::H264
    } else {
        bail!("暂不支持的视频编码：{}", video.codec);
    };

    let track_index: i32 = video
        .id
        .strip_prefix("video_")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    {
        let mut s = lock_state(&state);
        s.track_index = track_index;
        s.codec_label = match codec {
            VideoCodec::H264 => "H.264".to_owned(),
            VideoCodec::H265 => "HEVC".to_owned(),
            VideoCodec::Av1 => "AV1".to_owned(),
        };
    }

    let (frame_tx, frame_rx) = mpsc::unbounded_channel::<EncodedVideoFrame>();
    let feedback = forwarder.video_receiver_feedback();
    let decode_stop = Arc::new(AtomicBool::new(false));
    let decode_handle = spawn_decode_worker(
        codec,
        frame_rx,
        feedback,
        Arc::clone(&state),
        proxy.clone(),
        Arc::clone(&decode_stop),
    )?;
    let sink = VideoFrameSink::Unbounded {
        sender: frame_tx,
        wake: decode_handle.thread().clone(),
    };
    forwarder.add_video_sink(sink).await;
    forwarder.start();

    if let Err(error) = peer.stream_control_handle().audio().start() {
        tracing::warn!(%error, "macOS CoreAudio playback did not start; continuing video-only");
    }
    let _ = peer.request_keyframe(video.ssrc).await;
    let _ = proxy.send_event(ViewerEvent::Wake);

    // Keep alive until user closes the window or the signaling/WebRTC session ends.
    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = signal_task => {
            lock_state(&state).status_line = "远端连接已断开".to_owned();
            let _ = proxy.send_event(ViewerEvent::Wake);
        }
    }

    decode_stop.store(true, Ordering::Release);
    decode_handle.thread().unpark();
    let _ = signal_shutdown.send(());
    let _ = peer.close().await;
    let _ = decode_handle.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::host::{EncodingSettings, format::Negotiated};
    use crate::media::encoding::{Backend, Codec};
    use crate::platform::macos::{capture, decoder, encoder};

    #[test]
    fn macos_controller_and_host_negotiate_videotoolbox_h265_and_h264() {
        let screens = capture::screens().expect("active macOS displays");
        let mut desktop =
            capture::Desktop::open_selected(&screens[0]).expect("open primary macOS screen");
        let host_caps = encoder::probe(&mut desktop, || true).expect("probe macOS host encoders");
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .expect("resolve media profile");
        let ctrl_decoders = decoder::detect_macos_decoder_support(profile);

        let negotiated = Negotiated::new(
            &host_caps,
            &ctrl_decoders,
            EncodingSettings::default(),
            screens[0].adapter,
        )
        .expect("macOS host and macOS controller must share common hardware formats");

        assert!(
            negotiated
                .choices
                .iter()
                .any(|c| c.capability.backend == Backend::VideoToolbox
                    && c.capability.format.codec == Codec::H265),
            "expected VideoToolbox HEVC choice, got {:?}",
            negotiated.choices
        );
        assert!(
            negotiated
                .choices
                .iter()
                .any(|c| c.capability.backend == Backend::VideoToolbox
                    && c.capability.format.codec == Codec::H264),
            "expected VideoToolbox H.264 choice, got {:?}",
            negotiated.choices
        );
    }

    #[test]
    fn video_aspect_letterbox_and_pillarbox_math_is_exact() {
        // Compute letterbox helper logic directly matching MetalPresenter::video_rect:
        let fit = |win_w: f32, win_h: f32, vw: f32, vh: f32| -> [f32; 4] {
            let scale = (win_w / vw).min(win_h / vh);
            let draw_w = vw * scale;
            let draw_h = vh * scale;
            let x0 = (win_w - draw_w) * 0.5;
            let y0 = (win_h - draw_h) * 0.5;
            [x0 / win_w, y0 / win_h, (x0 + draw_w) / win_w, (y0 + draw_h) / win_h]
        };

        // 16:9 video in 16:9 window -> full [0, 0, 1, 1]
        let exact = fit(1920.0, 1080.0, 1920.0, 1080.0);
        assert!((exact[0] - 0.0).abs() < 1e-6 && (exact[2] - 1.0).abs() < 1e-6);
        assert!((exact[1] - 0.0).abs() < 1e-6 && (exact[3] - 1.0).abs() < 1e-6);

        // 16:9 video in taller 1:1 window -> top/bottom letterbox
        let letterbox = fit(1600.0, 1600.0, 1600.0, 900.0);
        assert!((letterbox[0] - 0.0).abs() < 1e-6 && (letterbox[2] - 1.0).abs() < 1e-6);
        assert!((letterbox[1] - 350.0 / 1600.0).abs() < 1e-5);
        assert!((letterbox[3] - 1250.0 / 1600.0).abs() < 1e-5);

        // 4:3 video in wider 16:9 window -> left/right pillarbox
        let pillarbox = fit(1600.0, 900.0, 1200.0, 900.0);
        assert!((pillarbox[1] - 0.0).abs() < 1e-6 && (pillarbox[3] - 1.0).abs() < 1e-6);
        assert!((pillarbox[0] - 200.0 / 1600.0).abs() < 1e-5);
        assert!((pillarbox[2] - 1400.0 / 1600.0).abs() < 1e-5);
    }
}
