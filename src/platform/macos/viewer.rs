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
    unlock::{self, UnlockCredential},
};
use crate::account::api::Purpose;
use crate::account::client::AuthenticatedClient;
use crate::features::remote_input::{BUTTONS, MouseMode, SystemCommand};
use crate::features::stream_control::StreamControlHandle;
use crate::media::decoder_result::VideoDecodeResult;
use crate::media::{ConnectionMediaOptions, LocalDisplayInfo, VideoCodec};
use crate::transport::direct::{self, Target, client::Auth};
use crate::transport::rtc::{
    EncodedVideoFrame, IceServer, MediaKind, NativePeer, RtpForwardConfig, VideoFrameSink,
    VideoReceiverFeedback,
};
use crate::transport::signal::{NegotiationEvent, SignalRole, SignalSession};
use anyhow::{Context, Result, bail};
use std::io::Read as _;
use std::path::Path;
use std::sync::{
    Arc, LazyLock, Mutex,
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

#[derive(Clone, Debug)]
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

impl ConnectTarget {
    pub(crate) fn display_label(&self) -> String {
        match self {
            Self::Direct { address, .. } => address.clone(),
            Self::Server { device_query } => device_query.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewerAction {
    None,
    Disconnect,
    Retry,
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
    host_device_id: String,
    route_details: String,
    hud_notice: Option<(String, Instant)>,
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
            host_device_id: String::new(),
            route_details: String::new(),
            hud_notice: None,
            stream_control: None,
            track_index: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ViewerEvent {
    Wake,
}

fn lock_state(s: &Mutex<SharedVideoState>) -> std::sync::MutexGuard<'_, SharedVideoState> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set_status(
    state: &Mutex<SharedVideoState>,
    proxy: &EventLoopProxy<ViewerEvent>,
    msg: impl Into<String>,
) {
    let msg = msg.into();
    eprintln!("[viewer] {msg}");
    lock_state(state).status_line = msg;
    let _ = proxy.send_event(ViewerEvent::Wake);
}

/// Install Farwing's bundled Latin/icon fonts plus macOS system CJK font into `egui`.
///
/// Farwing builds `egui` with `default-features = false`, so a fresh `egui::Context`
/// starts with zero fonts until fonts are explicitly installed.
pub(crate) fn install_macos_fonts(ctx: &egui::Context) -> bool {
    static FONTS: LazyLock<(egui::FontDefinitions, bool)> = LazyLock::new(|| {
        let mut fonts = egui::FontDefinitions::empty();
        macro_rules! load_bundled {
            ($name:literal, $scale:expr) => {{
                let mut bytes = Vec::new();
                flate2::read::ZlibDecoder::new(
                    include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".zlib")).as_slice(),
                )
                .read_to_end(&mut bytes)
                .expect("invalid bundled font");
                let bytes: &'static [u8] = Vec::leak(bytes);
                fonts.font_data.insert(
                    $name.into(),
                    Arc::new(egui::FontData::from_static(bytes).tweak(egui::FontTweak {
                        scale: $scale,
                        ..Default::default()
                    })),
                );
            }};
        }
        load_bundled!("Hack", 1.0);
        load_bundled!("Ubuntu-Light", 1.0);
        load_bundled!("NotoEmoji-Regular", 0.81);
        load_bundled!("emoji-icon-font", 0.90);

        fonts.families.insert(
            egui::FontFamily::Monospace,
            [
                "Hack",
                "Ubuntu-Light",
                "NotoEmoji-Regular",
                "emoji-icon-font",
            ]
            .map(String::from)
            .into(),
        );
        fonts.families.insert(
            egui::FontFamily::Proportional,
            ["Ubuntu-Light", "NotoEmoji-Regular", "emoji-icon-font"]
                .map(String::from)
                .into(),
        );

        let cjk_candidates = [
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        ];
        let mut has_cjk = false;
        for path in cjk_candidates {
            if !Path::new(path).is_file() {
                continue;
            }
            if let Ok(bytes) = std::fs::read(path) {
                let bytes: &'static [u8] = Vec::leak(bytes);
                let name = "macos-system-cjk".to_owned();
                fonts
                    .font_data
                    .insert(name.clone(), Arc::new(egui::FontData::from_static(bytes)));
                for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    fonts.families.entry(family).or_default().push(name.clone());
                }
                tracing::debug!(path, "installed macOS system CJK font for egui");
                has_cjk = true;
                break;
            }
        }
        (fonts, has_cjk)
    });

    let (fonts, has_cjk) = &*FONTS;
    ctx.set_fonts(fonts.clone());
    ctx.set_visuals(egui::Visuals::dark());
    *has_cjk
}

/// Establish a controller WebRTC session (direct or server) and return the active peer + forwarder.
pub(crate) async fn establish_controller_session(
    target: ConnectTarget,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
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

    let (mut signal, local_identity, host_name, host_device_id, host_platform, feature_policy, account_guard) =
        match target {
            ConnectTarget::Direct { address, code, ask } => {
                set_status(&state, &proxy, format!("正在直连 {address}…"));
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
                let host_device_id = connected.host.device_id.clone();
                let host_platform = connected.host.platform;
                let local_id = crate::transport::signal::identity::Local {
                    identity: local.identity,
                    pake: connected.pake_key,
                };
                (
                    connected.signal,
                    local_id,
                    host_name,
                    host_device_id,
                    Some(host_platform),
                    crate::account::feature_ability::FeaturePolicy::direct(),
                    None,
                )
            }
            ConnectTarget::Server { device_query } => {
                set_status(&state, &proxy, format!("正在通过服务器查找 {device_query}…"));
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
                set_status(&state, &proxy, format!("正在请求信令票据 ({})…", matched.alias));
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
                    matched.device_id,
                    Some(matched.platform),
                    crate::account::feature_ability::FeaturePolicy::direct(),
                    Some(client),
                )
            }
        };

    {
        let mut s = lock_state(&state);
        s.host_name = host_name.clone();
        s.host_device_id = host_device_id;
    }
    set_status(&state, &proxy, format!("直连认证通过，正在与 {host_name} 协商编解码…"));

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

    set_status(&state, &proxy, format!("正在与 {host_name} 建立 WebRTC ICE/DTLS 连接…"));
    let neg_state = Arc::clone(&state);
    let neg_proxy = proxy.clone();
    let neg_progress = |ev: NegotiationEvent| match ev {
        NegotiationEvent::OfferSent => {
            set_status(&neg_state, &neg_proxy, "已发送 SDP Offer，等待远端回应…");
        }
        NegotiationEvent::LocalCandidateSent { count: 1 } => {
            set_status(&neg_state, &neg_proxy, "正在交换 ICE 网络候选地址…");
        }
        NegotiationEvent::AnswerInstalled => {
            set_status(&neg_state, &neg_proxy, "已收到远端 Answer，正在打通 UDP/DTLS…");
        }
        NegotiationEvent::RemoteCandidateInstalled { count: 1 } => {
            set_status(&neg_state, &neg_proxy, "已收到远端 ICE 候选地址，正在连通媒体路径…");
        }
        NegotiationEvent::Connected => {
            set_status(&neg_state, &neg_proxy, "WebRTC 媒体链路已连通！");
        }
        _ => {}
    };

    signal
        .negotiate(&control, &peer, Some(&neg_progress))
        .await
        .context("WebRTC SDP/ICE negotiation failed")?;

    let route = peer.selected_route_details().await.unwrap_or_default();
    sc.network_control().connected(true);

    {
        let mut s = lock_state(&state);
        s.route_details = route.clone();
        s.stream_control = Some(sc);
    }
    set_status(
        &state,
        &proxy,
        if route.is_empty() {
            format!("已连接到 {host_name}，等待视频流…")
        } else {
            format!("已连接到 {host_name}（{route}），等待视频流…")
        },
    );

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

/// Active remote desktop viewer session, usable both standalone (`Farwing connect`)
/// and embedded inside the native macOS Control Center (`Farwing gui`).
pub(crate) struct ActiveViewer {
    target: ConnectTarget,
    proxy: EventLoopProxy<ViewerEvent>,
    state: Arc<Mutex<SharedVideoState>>,
    cancel: CancellationToken,
    bg_thread: Option<std::thread::JoinHandle<()>>,
    video_norm_rect: [f32; 4],
    top_inset_px: f32,
    hud_expanded: bool,
    controlling: bool,
    auto_control_pending: bool,
    window_focused: bool,
    relative_mouse: bool,
    pressed_buttons: u32,
    pressed_keys: std::collections::HashSet<u32>,
    surrender_egui_focus_next_frame: bool,
    last_remote_notice_seq: u64,
    last_mouse_error: Option<String>,
    auto_unlock_attempted: bool,
    unlock_in_progress: Arc<AtomicBool>,
    unlock_drawer_open: bool,
    unlock_password_input: String,
    unlock_auto_enabled: bool,
    unlock_cache: Option<(String, Option<UnlockCredential>)>,
    last_frame_count: u64,
}

impl ActiveViewer {
    pub(crate) fn start(target: ConnectTarget, proxy: EventLoopProxy<ViewerEvent>) -> Result<Self> {
        let state = Arc::new(Mutex::new(SharedVideoState::default()));
        let cancel = CancellationToken::new();
        let bg_target = target.clone();
        let bg_state = Arc::clone(&state);
        let bg_cancel = cancel.clone();
        let bg_proxy = proxy.clone();
        let bg_thread = std::thread::Builder::new()
            .name("macos-viewer-net".into())
            .spawn(move || {
                let rt = match tokio::runtime::Runtime::new() {
                    Ok(rt) => rt,
                    Err(error) => {
                        let msg = format!("Tokio runtime failed: {error}");
                        eprintln!("[viewer] {msg}");
                        lock_state(&bg_state).error = Some(msg);
                        let _ = bg_proxy.send_event(ViewerEvent::Wake);
                        return;
                    }
                };
                rt.block_on(async move {
                    let res = run_viewer_session(
                        bg_target,
                        bg_cancel.clone(),
                        Arc::clone(&bg_state),
                        bg_proxy.clone(),
                    )
                    .await;
                    if let Err(error) = res
                        && !bg_cancel.is_cancelled()
                    {
                        let msg = format!("连接失败：{error:#}");
                        eprintln!("[viewer] {msg}");
                        lock_state(&bg_state).error = Some(msg);
                        let _ = bg_proxy.send_event(ViewerEvent::Wake);
                    }
                });
            })
            .context("spawn macOS viewer network thread")?;

        Ok(Self {
            target,
            proxy,
            state,
            cancel,
            bg_thread: Some(bg_thread),
            video_norm_rect: [0.0, 0.0, 1.0, 1.0],
            top_inset_px: 0.0,
            hud_expanded: true,
            controlling: false,
            auto_control_pending: true,
            window_focused: true,
            relative_mouse: false,
            pressed_buttons: 0,
            pressed_keys: std::collections::HashSet::new(),
            surrender_egui_focus_next_frame: false,
            last_remote_notice_seq: 0,
            last_mouse_error: None,
            auto_unlock_attempted: false,
            unlock_in_progress: Arc::new(AtomicBool::new(false)),
            unlock_drawer_open: false,
            unlock_password_input: String::new(),
            unlock_auto_enabled: true,
            unlock_cache: None,
            last_frame_count: 0,
        })
    }

    pub(crate) fn target(&self) -> &ConnectTarget {
        &self.target
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(crate) fn stop_async(mut self) {
        self.cancel.cancel();
        if let Some(handle) = self.bg_thread.take() {
            // Detach cleanup onto a short helper thread so UI returns immediately
            // even if a TCP dial or WebRTC close takes a moment to unwind.
            let _ = std::thread::Builder::new()
                .name("macos-viewer-cleanup".into())
                .spawn(move || {
                    let _ = handle.join();
                });
        }
    }

    pub(crate) fn latest_frame(&self) -> Option<CvPixelBuffer> {
        lock_state(&self.state).latest.clone()
    }

    pub(crate) fn set_video_norm_rect(&mut self, rect: [f32; 4]) {
        self.video_norm_rect = rect;
    }

    pub(crate) fn top_inset_px(&self) -> f32 {
        self.top_inset_px
    }

    pub(crate) fn poll_new_frame(&mut self) -> bool {
        let count = lock_state(&self.state).frames_decoded;
        if count != self.last_frame_count {
            self.last_frame_count = count;
            true
        } else {
            false
        }
    }

    fn map_cursor_to_remote(&self, win: &Window, px_x: f64, px_y: f64) -> Option<(f64, f64)> {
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
        let ux = ((nx - f64::from(left)) / rw).clamp(0.0, 1.0 - 1e-6);
        let uy = ((ny - f64::from(top)) / rh).clamp(0.0, 1.0 - 1e-6);
        Some((ux, uy))
    }

    fn is_streaming(&self) -> bool {
        let s = lock_state(&self.state);
        s.latest.is_some() && s.error.is_none()
    }

    fn set_hud_notice(&mut self, msg: impl Into<String>) {
        lock_state(&self.state).hud_notice =
            Some((msg.into(), Instant::now() + Duration::from_secs(4)));
        let _ = self.proxy.send_event(ViewerEvent::Wake);
    }

    fn target_vault_key(&self) -> Option<String> {
        match &self.target {
            ConnectTarget::Direct { address, .. } => unlock::direct_target_key(address),
            ConnectTarget::Server { device_query } => unlock::server_target_key(device_query),
        }
    }

    fn host_device_id(&self) -> Option<String> {
        let id = lock_state(&self.state).host_device_id.clone();
        (!id.is_empty()).then_some(id)
    }

    fn saved_unlock_cred(&mut self) -> Option<UnlockCredential> {
        let host_id = self.host_device_id();
        let target_key = self.target_vault_key();
        let cache_tag = format!(
            "{}|{}",
            host_id.as_deref().unwrap_or(""),
            target_key.as_deref().unwrap_or("")
        );
        if let Some((tag, cred)) = &self.unlock_cache
            && tag == &cache_tag
        {
            return cred.clone();
        }
        let loaded = unlock::load_for_host(host_id.as_deref(), target_key.as_deref());
        if let Some(c) = &loaded {
            self.unlock_auto_enabled = c.auto_unlock;
        }
        self.unlock_cache = Some((cache_tag, loaded.clone()));
        loaded
    }

    fn save_unlock_cred(&mut self, password: &str, auto_unlock: bool) -> Result<()> {
        let cred = UnlockCredential {
            password: password.to_owned(),
            auto_unlock,
        };
        let mut saved_any = false;
        if let Some(dk) = self.host_device_id().and_then(|id| unlock::device_key(&id)) {
            unlock::save(&dk, &cred)?;
            saved_any = true;
        }
        if let Some(tk) = self.target_vault_key() {
            unlock::save(&tk, &cred)?;
            saved_any = true;
        }
        anyhow::ensure!(saved_any, "无法确定目标主机标识");
        self.unlock_cache = None;
        Ok(())
    }

    fn clear_unlock_cred(&mut self) {
        if let Some(dk) = self.host_device_id().and_then(|id| unlock::device_key(&id)) {
            let _ = unlock::delete(&dk);
        }
        if let Some(tk) = self.target_vault_key() {
            let _ = unlock::delete(&tk);
        }
        self.unlock_password_input.clear();
        self.unlock_cache = None;
    }

    fn trigger_unlock(&mut self, password: String, automatic: bool) {
        let Some((sc, _)) = self.current_screen_id() else {
            return;
        };
        if sc.mouse().mode() == MouseMode::View {
            let mode = if self.relative_mouse {
                MouseMode::Remote
            } else {
                MouseMode::Local
            };
            if let Err(error) = sc.set_mouse_mode(mode) {
                self.set_hud_notice(format!("无法开启控制：{error:#}"));
                return;
            }
            self.controlling = true;
            self.auto_control_pending = false;
        }
        self.maybe_confirm_neutral(&sc);
        if self
            .unlock_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.set_hud_notice("正在执行解锁，请稍候…");
            return;
        }
        self.set_hud_notice(if automatic {
            "检测到 Windows 锁屏，正在自动解锁…"
        } else {
            "正在发送一键解锁…"
        });
        let flag = Arc::clone(&self.unlock_in_progress);
        let state = Arc::clone(&self.state);
        let proxy = self.proxy.clone();
        let cancel = self.cancel.clone();
        let spawn = std::thread::Builder::new()
            .name("macos-win-unlock".into())
            .spawn(move || {
                let res = unlock::run_unlock_sequence(sc, INPUT_OWNER, password, cancel, automatic);
                flag.store(false, Ordering::Release);
                let notice = match res {
                    Ok(()) => {
                        if automatic {
                            "已发送自动解锁密码".to_owned()
                        } else {
                            "已发送解锁密码".to_owned()
                        }
                    }
                    Err(error) => format!("解锁失败：{error:#}"),
                };
                lock_state(&state).hud_notice =
                    Some((notice, Instant::now() + Duration::from_secs(5)));
                let _ = proxy.send_event(ViewerEvent::Wake);
            });
        if let Err(error) = spawn {
            self.unlock_in_progress.store(false, Ordering::Release);
            self.set_hud_notice(format!("启动解锁线程失败：{error}"));
        }
    }

    fn maybe_auto_unlock(&mut self, controlling: bool, sc: Option<&StreamControlHandle>) {
        if self.auto_unlock_attempted || !controlling || self.unlock_drawer_open {
            return;
        }
        let Some(sc) = sc else {
            return;
        };
        if !sc.mouse().supports_system_commands() {
            return;
        }
        // Strict safety guard: ONLY auto-type when the host explicitly reports
        // it is on the lock/sign-in screen (`Some(true)`).
        if sc.host_locked() != Some(true) {
            return;
        }
        let Some(cred) = self.saved_unlock_cred() else {
            return;
        };
        if !cred.auto_unlock {
            return;
        }
        self.auto_unlock_attempted = true;
        self.trigger_unlock(cred.password, true);
    }

    fn maybe_confirm_neutral(&self, sc: &StreamControlHandle) {
        if sc.mouse().waiting_for_neutral()
            && self.pressed_buttons == 0
            && self.pressed_keys.is_empty()
        {
            sc.mouse().confirm_neutral(sc.mouse().activation_generation());
        }
    }

    fn maybe_auto_enable_control(&mut self, has_frame: bool) {
        if !has_frame || !self.auto_control_pending || !self.window_focused {
            return;
        }
        let Some((sc, _)) = self.current_screen_id() else {
            return;
        };
        let _ = sc.restore_input_control();
        if sc.mouse().mode() == MouseMode::View {
            let mode = if self.relative_mouse {
                MouseMode::Remote
            } else {
                MouseMode::Local
            };
            let _ = sc.set_mouse_mode(mode);
        }
        if sc.mouse().mode() != MouseMode::View {
            self.maybe_confirm_neutral(&sc);
            self.controlling = true;
            self.auto_control_pending = false;
        }
    }

    fn sync_control_state(&mut self) -> bool {
        if let Some((sc, _)) = self.current_screen_id() {
            self.maybe_confirm_neutral(&sc);
            self.controlling = sc.mouse().mode() != MouseMode::View;
        } else {
            self.controlling = false;
        }
        self.controlling
    }

    fn send_ctrl_alt_del(&mut self) {
        let Some((sc, _)) = self.current_screen_id() else {
            return;
        };
        if sc.mouse().mode() == MouseMode::View {
            let mode = if self.relative_mouse {
                MouseMode::Remote
            } else {
                MouseMode::Local
            };
            if let Err(error) = sc.set_mouse_mode(mode) {
                self.set_hud_notice(format!("无法开启控制：{error:#}"));
                return;
            }
            self.controlling = true;
            self.auto_control_pending = false;
        }
        self.maybe_confirm_neutral(&sc);
        if sc.control_turn_pending() {
            self.set_hud_notice("正在确认控制权并发送 Ctrl+Alt+Del…");
            let state = Arc::clone(&self.state);
            let proxy = self.proxy.clone();
            let cancel = self.cancel.clone();
            let _ = std::thread::Builder::new()
                .name("macos-send-sas".into())
                .spawn(move || {
                    let res = unlock::wait_control_turn_ready(
                        &sc,
                        &cancel,
                        false,
                        Duration::from_secs(3),
                    )
                    .and_then(|ready| {
                        if ready {
                            sc.mouse().system_command(INPUT_OWNER, SystemCommand::Sas)
                        } else {
                            Ok(())
                        }
                    });
                    let notice = match res {
                        Ok(()) => "已发送 Ctrl+Alt+Del".to_owned(),
                        Err(error) => format!("发送 Ctrl+Alt+Del 失败：{error:#}"),
                    };
                    lock_state(&state).hud_notice =
                        Some((notice, Instant::now() + Duration::from_secs(4)));
                    let _ = proxy.send_event(ViewerEvent::Wake);
                });
            return;
        }
        match sc.mouse().system_command(INPUT_OWNER, SystemCommand::Sas) {
            Ok(()) => self.set_hud_notice("已发送 Ctrl+Alt+Del"),
            Err(error) => self.set_hud_notice(format!("发送 Ctrl+Alt+Del 失败：{error:#}")),
        }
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
        self.auto_control_pending = false;
        let next = sc.mouse().mode() == MouseMode::View;
        let mode = if !next {
            MouseMode::View
        } else if self.relative_mouse {
            MouseMode::Remote
        } else {
            MouseMode::Local
        };
        match sc.set_mouse_mode(mode) {
            Ok(()) => {
                if next {
                    self.maybe_confirm_neutral(&sc);
                }
                self.controlling = next;
            }
            Err(error) => {
                self.set_hud_notice(format!("控制切换失败：{error:#}"));
            }
        }
    }

    pub(crate) fn draw_ui(
        &mut self,
        ui: &mut egui::Ui,
        win: &Window,
        embedded: bool,
    ) -> ViewerAction {
        let (frame, host_name, codec_label, hw_dec, fps, dec_ms, route, status_line, error_msg, sc_opt, hud_notice) = {
            let mut s = lock_state(&self.state);
            if s.hud_notice
                .as_ref()
                .is_some_and(|(_, until)| Instant::now() >= *until)
            {
                s.hud_notice = None;
            }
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
                s.stream_control.clone(),
                s.hud_notice.as_ref().map(|(msg, _)| msg.clone()),
            )
        };
        let has_sc = sc_opt.is_some();
        let supports_sys_cmd = sc_opt
            .as_ref()
            .is_some_and(|sc| sc.mouse().supports_system_commands());
        let sas_available = sc_opt
            .as_ref()
            .is_some_and(|sc| sc.peer_supports(crate::protocol::peer::feature::INPUT_SAS));
        let host_locked = sc_opt.as_ref().and_then(|sc| sc.host_locked());

        self.maybe_auto_enable_control(frame.is_some() && error_msg.is_none());
        let controlling = self.sync_control_state();
        if let Some(sc) = sc_opt.as_ref() {
            let snap = sc.snapshot();
            if let Some((seq, notice, _)) = snap.remote_notice
                && seq != self.last_remote_notice_seq
            {
                self.last_remote_notice_seq = seq;
                self.set_hud_notice(notice);
            }
            let mouse_err = sc.mouse().error();
            if mouse_err != self.last_mouse_error {
                if let Some(err) = &mouse_err {
                    self.set_hud_notice(format!("键鼠输入异常：{err}"));
                }
                self.last_mouse_error = mouse_err;
            }
        }
        self.maybe_auto_unlock(controlling, sc_opt.as_ref());
        let saved_cred = if supports_sys_cmd {
            self.saved_unlock_cred()
        } else {
            None
        };
        let unlock_busy = self.unlock_in_progress.load(Ordering::Acquire);

        let mut want_toggle_control = false;
        let mut want_toggle_relative = false;
        let mut want_send_sas = false;
        let mut want_one_click_unlock = false;
        let mut want_toggle_unlock_drawer = false;
        let mut want_toggle_fullscreen = false;
        let mut want_disconnect = false;
        let mut want_retry = false;
        let mut want_toggle_hud = false;

        let relative = self.relative_mouse;
        let hud_expanded = self.hud_expanded;
        let resolution_label = frame
            .as_ref()
            .map(|pb| format!("{}x{}", pb.width, pb.height))
            .unwrap_or_else(|| "—".to_owned());

        // Top compact floating HUD bar (right-aligned actions first so route text never overlaps)
        egui::Panel::top("farwing_macos_hud")
            .frame(
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgba_unmultiplied(18, 22, 28, 225))
                    .inner_margin(egui::Margin::symmetric(10, 6)),
            )
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let disc_label = if embedded { "断开并返回" } else { "断开" };
                    if ui.button(disc_label).clicked() {
                        want_disconnect = true;
                    }
                    if ui.button("全屏").clicked() {
                        want_toggle_fullscreen = true;
                    }
                    if has_sc {
                        if ui.selectable_label(relative, "相对鼠标").clicked() {
                            want_toggle_relative = true;
                        }
                        let ctrl_label = if controlling { "控制中" } else { "仅观看" };
                        if ui.selectable_label(controlling, ctrl_label).clicked() {
                            want_toggle_control = true;
                        }
                        if supports_sys_cmd {
                            let btn = ui
                                .add_enabled(sas_available, egui::Button::new("Ctrl+Alt+Del"))
                                .on_disabled_hover_text(
                                    "被控未安装后台服务或输入驱动，无法发送 Ctrl+Alt+Del",
                                );
                            if btn.clicked() {
                                want_send_sas = true;
                            }
                            let pwd_label = if saved_cred.is_some() {
                                "锁屏密码✓"
                            } else {
                                "锁屏密码"
                            };
                            if ui
                                .selectable_label(self.unlock_drawer_open, pwd_label)
                                .clicked()
                            {
                                want_toggle_unlock_drawer = true;
                            }
                            let unlock_label = if unlock_busy { "解锁中…" } else { "一键解锁" };
                            let unlock_btn = ui
                                .add_enabled(!unlock_busy, egui::Button::new(unlock_label))
                                .on_hover_text(if saved_cred.is_some() {
                                    "使用已保存的 Windows 密码发送 Ctrl+Alt+Del 并自动输入解锁"
                                } else {
                                    "尚未保存此主机的 Windows 密码，点击打开设置"
                                });
                            if unlock_btn.clicked() {
                                want_one_click_unlock = true;
                            }
                        }
                    }
                    if ui
                        .button(if hud_expanded { "精简" } else { "详情" })
                        .clicked()
                    {
                        want_toggle_hud = true;
                    }

                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.strong(
                            egui::RichText::new(if host_name.is_empty() {
                                self.target.display_label()
                            } else {
                                host_name.clone()
                            })
                            .color(egui::Color32::WHITE),
                        );
                        ui.separator();
                        if let Some(notice) = &hud_notice {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(notice)
                                        .color(egui::Color32::from_rgb(255, 210, 110)),
                                )
                                .truncate(),
                            );
                        } else if hud_expanded {
                            let dec_tag = if codec_label.is_empty() {
                                "等待视频".to_owned()
                            } else if hw_dec {
                                format!("{codec_label} · VT硬件 · {resolution_label}")
                            } else {
                                format!("{codec_label} · {resolution_label}")
                            };
                            let summary = if route.is_empty() {
                                format!("{dec_tag} · {fps:.0} FPS · 解码 {dec_ms:.1} ms")
                            } else {
                                format!("{dec_tag} · {fps:.0} FPS · {dec_ms:.1} ms · {route}")
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(summary).color(egui::Color32::LIGHT_GRAY),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });

        // Inline unlock password drawer right below HUD bar (local-only keyboard input)
        if supports_sys_cmd && self.unlock_drawer_open {
            let mut want_save_only = false;
            let mut want_save_and_unlock = false;
            let mut want_clear_pwd = false;
            let mut want_close_drawer = false;
            egui::Panel::top("farwing_macos_unlock_drawer")
                .frame(
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgba_unmultiplied(24, 30, 40, 240))
                        .inner_margin(egui::Margin::symmetric(12, 8)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Windows 登录密码：")
                                .color(egui::Color32::WHITE),
                        );
                        let hint = if saved_cred.is_some() {
                            "已保存（留空沿用旧密码，输入则更新）"
                        } else {
                            "输入 Windows 登录密码（仅存本机 0600 保险库）"
                        };
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.unlock_password_input)
                                .password(true)
                                .hint_text(hint)
                                .desired_width(240.0),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            want_save_and_unlock = true;
                        }
                        ui.checkbox(&mut self.unlock_auto_enabled, "下次锁屏自动解锁");
                        if ui.button("保存并解锁").clicked() {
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
                                .color(egui::Color32::from_rgb(155, 168, 186)),
                        );
                    });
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
                            self.unlock_drawer_open = false;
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
                self.unlock_drawer_open = false;
            }
        }

        // Record the exact pixel bottom of the top HUD + optional unlock drawer so
        // MetalPresenter fits the remote video strictly underneath (no overlap, exact mouse coords).
        self.top_inset_px = ui.available_rect_before_wrap().min.y * ui.ctx().pixels_per_point();

        // Center status/error banner when no video frame has arrived yet
        if frame.is_none() || error_msg.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.36).max(32.0));
                        if let Some(err) = &error_msg {
                            ui.label(
                                egui::RichText::new(err)
                                    .size(16.0)
                                    .color(egui::Color32::from_rgb(255, 110, 110)),
                            );
                            ui.add_space(16.0);
                            ui.horizontal(|ui| {
                                ui.add_space(((ui.available_width() - 220.0) * 0.5).max(0.0));
                                if ui.button("重试连接").clicked() {
                                    want_retry = true;
                                }
                                ui.add_space(8.0);
                                let back_label = if embedded { "返回主界面" } else { "关闭窗口" };
                                if ui.button(back_label).clicked() {
                                    want_disconnect = true;
                                }
                            });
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

        if want_toggle_hud {
            self.hud_expanded = !self.hud_expanded;
        }
        if want_send_sas {
            self.send_ctrl_alt_del();
        }
        if want_toggle_unlock_drawer {
            self.unlock_drawer_open = !self.unlock_drawer_open;
        }
        if want_one_click_unlock {
            if let Some(cred) = self.saved_unlock_cred() {
                self.unlock_drawer_open = false;
                self.trigger_unlock(cred.password, false);
            } else {
                self.unlock_drawer_open = true;
                self.set_hud_notice("请先输入并保存此 Windows 主机的登录密码");
            }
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
                    MouseMode::Local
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
        // Keep keyboard focus off HUD buttons while streaming so Space/Enter/Tab
        // always reach the remote desktop instead of re-triggering toolbar buttons.
        let surrender_from_click = std::mem::take(&mut self.surrender_egui_focus_next_frame);
        if frame.is_some()
            && error_msg.is_none()
            && !self.unlock_drawer_open
            && (surrender_from_click
                || want_toggle_hud
                || want_send_sas
                || want_one_click_unlock
                || want_toggle_control
                || want_toggle_relative
                || want_toggle_fullscreen)
        {
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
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

    pub(crate) fn handle_window_event(&mut self, win: &Window, event: &WindowEvent, consumed: bool) {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                if !consumed && self.sync_control_state() {
                    if let (Some((ux, uy)), Some((sc, screen_id))) = (
                        self.map_cursor_to_remote(win, position.x, position.y),
                        self.current_screen_id(),
                    ) && !sc.mouse().relative_mode()
                    {
                        sc.mouse().absolute(INPUT_OWNER, screen_id, ux, uy);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let mask = match button {
                    MouseButton::Left => Some(BUTTONS[0]),
                    MouseButton::Right => Some(BUTTONS[1]),
                    MouseButton::Middle => Some(BUTTONS[2]),
                    MouseButton::Back => Some(BUTTONS[3]),
                    MouseButton::Forward => Some(BUTTONS[4]),
                    MouseButton::Other(_) => None,
                };
                if let Some(mask) = mask {
                    let pressed = *state == ElementState::Pressed;
                    // Confirm neutral BEFORE recording the new press so the very
                    // first click after control activates is never dropped.
                    let active = self.sync_control_state();
                    if pressed {
                        if !consumed {
                            self.pressed_buttons |= mask;
                            if !self.unlock_drawer_open {
                                self.surrender_egui_focus_next_frame = true;
                            }
                        }
                    } else {
                        self.pressed_buttons &= !mask;
                    }
                    if (!consumed || !pressed)
                        && active
                        && let Some((sc, _)) = self.current_screen_id()
                    {
                        sc.mouse().button(INPUT_OWNER, mask, pressed);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if !consumed && self.sync_control_state() {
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
                if let PhysicalKey::Code(code) = event.physical_key
                    && let Some(usage) = winit_keycode_to_hid(code)
                {
                    let pressed = event.state == ElementState::Pressed;
                    let forward_allowed = !self.unlock_drawer_open && (self.is_streaming() || !consumed);
                    // Confirm neutral BEFORE recording the new key press so the
                    // very first key after control activates is never dropped.
                    let active = self.sync_control_state();
                    if pressed {
                        if forward_allowed {
                            self.pressed_keys.insert(usage);
                        }
                    } else {
                        self.pressed_keys.remove(&usage);
                    }
                    if (forward_allowed || !pressed)
                        && active
                        && let Some((sc, _)) = self.current_screen_id()
                    {
                        sc.mouse().key(INPUT_OWNER, usage, pressed);
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = *focused;
                if !*focused {
                    self.pressed_buttons = 0;
                    self.pressed_keys.clear();
                    if let Some((sc, _)) = self.current_screen_id() {
                        sc.mouse().pause_owner(INPUT_OWNER);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_device_event(&mut self, event: &DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.sync_control_state()
            && let Some((sc, _)) = self.current_screen_id()
            && sc.mouse().relative_mode()
        {
            sc.mouse()
                .relative(INPUT_OWNER, dx.round() as i32, dy.round() as i32);
        }
    }
}

struct MacViewerApp {
    title: String,
    proxy: EventLoopProxy<ViewerEvent>,
    viewer: Option<ActiveViewer>,
    window: Option<Arc<Window>>,
    presenter: Option<MetalPresenter>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    last_hud_refresh: Instant,
    startup_error: Option<String>,
}

impl MacViewerApp {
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
        let frame = self.viewer.as_ref().and_then(ActiveViewer::latest_frame);
        let mut action = ViewerAction::None;

        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            if let Some(viewer) = self.viewer.as_mut() {
                action = viewer.draw_ui(ui, &win, false);
            }
        });

        egui_state.handle_platform_output(&win, full_output.platform_output);
        let primitives = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        presenter.apply_textures_delta(&full_output.textures_delta);
        let top_inset_px = self.viewer.as_ref().map_or(0.0, ActiveViewer::top_inset_px);
        let norm_rect = presenter.render(frame.as_ref(), &primitives, top_inset_px);
        presenter.free_textures(&full_output.textures_delta.free);
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.set_video_norm_rect(norm_rect);
        }

        if action == ViewerAction::Retry {
            if let Some(prev) = self.viewer.take() {
                let target = prev.target().clone();
                prev.stop_async();
                if let Ok(next) = ActiveViewer::start(target, self.proxy.clone()) {
                    self.viewer = Some(next);
                }
            }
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
                self.startup_error = Some(format!("创建 macOS 窗口失败：{error}"));
                event_loop.exit();
                return;
            }
        };
        let scale = win.scale_factor() as f32;
        let size = win.inner_size();
        let ns_view = match win.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::AppKit(h)) => h.ns_view.as_ptr(),
            other => {
                self.startup_error = Some(format!("无法获取 macOS NSView：{other:?}"));
                event_loop.exit();
                return;
            }
        };
        match unsafe { MetalPresenter::new(ns_view, size.width, size.height, scale) } {
            Ok(presenter) => self.presenter = Some(presenter),
            Err(error) => {
                self.startup_error = Some(format!("初始化 Metal 渲染失败：{error:#}"));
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

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: ViewerEvent) {
        match event {
            ViewerEvent::Wake => {
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.viewer.as_ref().is_none_or(ActiveViewer::is_cancelled) {
            event_loop.exit();
            return;
        }
        let consumed = if let (Some(win), Some(egui_state)) =
            (self.window.as_ref(), self.egui_state.as_mut())
        {
            let resp = egui_state.on_window_event(win, &event);
            if resp.repaint {
                win.request_redraw();
            }
            resp.consumed
        } else {
            false
        };

        match &event {
            WindowEvent::CloseRequested => {
                if let Some(viewer) = self.viewer.as_ref() {
                    viewer.cancel();
                }
                event_loop.exit();
                return;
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
                    presenter.resize(sz.width, sz.height, *scale_factor as f32);
                    win.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {
                if let (Some(win), Some(viewer)) = (self.window.as_ref(), self.viewer.as_mut()) {
                    viewer.handle_window_event(win, &event, consumed);
                }
            }
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.handle_device_event(&event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.viewer.as_ref().is_none_or(ActiveViewer::is_cancelled) {
            event_loop.exit();
            return;
        }
        let has_new = self
            .viewer
            .as_mut()
            .is_some_and(ActiveViewer::poll_new_frame);
        if has_new || self.last_hud_refresh.elapsed() >= Duration::from_millis(250) {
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
    let title = format!("Farwing — {}", target.display_label());
    let event_loop = EventLoop::<ViewerEvent>::with_user_event()
        .build()
        .context("failed to create macOS winit EventLoop")?;
    let proxy = event_loop.create_proxy();
    let viewer = ActiveViewer::start(target, proxy.clone())?;

    let egui_ctx = egui::Context::default();
    install_macos_fonts(&egui_ctx);

    let mut app = MacViewerApp {
        title,
        proxy,
        viewer: Some(viewer),
        window: None,
        presenter: None,
        egui_ctx,
        egui_state: None,
        last_hud_refresh: Instant::now(),
        startup_error: None,
    };

    let run_result = event_loop.run_app(&mut app);
    if let Some(viewer) = app.viewer.take() {
        viewer.stop_async();
    }
    if let Some(err) = app.startup_error {
        bail!("{err}");
    }
    run_result.context("macOS viewer event loop failed")
}

async fn run_viewer_session(
    target: ConnectTarget,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
) -> Result<()> {
    let (peer, mut forwarder, signal_shutdown, signal_task, _account_guard) =
        establish_controller_session(target, cancel.clone(), Arc::clone(&state), proxy.clone())
            .await?;

    // Wait for first video track announcement from the host (check already-registered track first).
    let video = if let Some(track) = forwarder.selected_metadata() {
        track
    } else {
        loop {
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
        }
    };
    eprintln!("[viewer] 收到视频轨 id={} codec={} ssrc={}", video.id, video.codec, video.ssrc);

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
    peer.set_stream_video_stream(codec, track_index);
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

    #[test]
    fn macos_viewer_fonts_render_ascii_and_cjk() {
        let ctx = egui::Context::default();
        let has_cjk = install_macos_fonts(&ctx);
        assert!(has_cjk, "expected macOS system CJK font to be loaded");

        let mut ascii_width = 0.0f32;
        let mut cjk_width = 0.0f32;
        let mut distinct_cjk_uvs = std::collections::BTreeSet::<(u32, u32)>::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font_id = egui::FontId::proportional(16.0);
            ascii_width = ui
                .painter()
                .layout_no_wrap("Farwing 60 FPS".to_owned(), font_id.clone(), egui::Color32::WHITE)
                .size()
                .x;
            let cjk_galley = ui.painter().layout_no_wrap(
                "正在直连详情全屏断开".to_owned(),
                font_id,
                egui::Color32::WHITE,
            );
            cjk_width = cjk_galley.size().x;
            for row in &cjk_galley.rows {
                for g in &row.glyphs {
                    if g.uv_rect.size.x > 0.0 && g.uv_rect.size.y > 0.0 {
                        distinct_cjk_uvs.insert((u32::from(g.uv_rect.min[0]), u32::from(g.uv_rect.min[1])));
                    }
                }
            }
        });
        assert!(!out.textures_delta.set.is_empty(), "expected egui font atlas texture delta");
        out.textures_delta.clear();
        assert!(ascii_width > 40.0, "expected non-zero ASCII width, got {ascii_width}");
        assert!(cjk_width > 120.0, "expected full-width CJK glyphs (~160px for 10 chars at 16pt), got {cjk_width}");
        assert!(
            distinct_cjk_uvs.len() >= 9,
            "expected distinct rasterized CJK glyphs in font atlas, got only {}",
            distinct_cjk_uvs.len()
        );
    }

    #[test]
    fn remote_input_confirms_neutral_before_accepting_keys_and_sas() {
        let input = crate::features::remote_input::RemoteInput::default();
        input.set_keyboard_platform(farwing_protocol::Platform::Windows);
        input.set_ready(true);
        input.enable(MouseMode::Smart, false).expect("enable Smart mouse mode");
        assert!(input.waiting_for_neutral(), "enable must enter waiting_for_neutral");
        assert!(
            input.system_command(INPUT_OWNER, SystemCommand::Sas).is_err(),
            "SAS must be rejected before confirm_neutral"
        );
        let key_a = winit_keycode_to_hid(winit::keyboard::KeyCode::KeyA).expect("KeyA HID");
        assert!(
            !input.key(INPUT_OWNER, key_a, true),
            "keys must be rejected before confirm_neutral"
        );

        input.confirm_neutral(input.activation_generation());
        assert!(!input.waiting_for_neutral(), "confirm_neutral must clear neutral gate");
        input
            .system_command(INPUT_OWNER, SystemCommand::Sas)
            .expect("SAS must succeed after confirm_neutral");
        assert!(
            input.key(INPUT_OWNER, key_a, true),
            "keys must be accepted after confirm_neutral"
        );
        assert!(
            input.key(INPUT_OWNER, key_a, false),
            "key release must be accepted"
        );
    }

    #[tokio::test]
    async fn end_to_end_mouse_keyboard_and_cross_platform_wire_roundtrip() {
        use crate::features::host::input::wire::{self as host_wire, Event as HostEvent};
        use crate::features::remote_input::{InputWork, RemoteInput};
        use winit::keyboard::KeyCode;

        // 1) DirectHello on macOS must honestly advertise Platform::Macos.
        let local = crate::transport::direct::LocalDevice::from_identity(
            crate::account::api::ClientIdentity::new("test-client", "test-mac-id", &[0x42u8; 32])
                .expect("build test client identity"),
            "test-mac".to_owned(),
        )
        .expect("build local test device");
        let hello = crate::transport::direct::hello(&local, "host", &[7u8; 32], vec![], 28890);
        assert_eq!(hello.platform, farwing_protocol::Platform::Macos);

        // 2) RemoteInput must allow keyboard typing to macOS hosts while keeping SAS Windows-only.
        let mac_input = RemoteInput::default();
        mac_input.set_keyboard_platform(farwing_protocol::Platform::Macos);
        mac_input.set_ready(true);
        mac_input.enable(MouseMode::Local, false).unwrap();
        mac_input.confirm_neutral(mac_input.activation_generation());
        assert!(mac_input.keyboard_supported());
        assert!(!mac_input.supports_system_commands());
        assert!(mac_input.system_command(INPUT_OWNER, SystemCommand::Sas).is_err());
        let key_a = winit_keycode_to_hid(KeyCode::KeyA).unwrap();
        assert!(mac_input.key(INPUT_OWNER, key_a, true));
        assert!(mac_input.key(INPUT_OWNER, key_a, false));

        // 3) Full Windows host input roundtrip: absolute, all 5 buttons, wheel, and keyboard -> host wire decode.
        let win_input = RemoteInput::default();
        win_input.set_keyboard_platform(farwing_protocol::Platform::Windows);
        win_input.set_ready(true);
        win_input.enable(MouseMode::Local, false).unwrap();
        win_input.confirm_neutral(win_input.activation_generation());

        // Absolute coord clamped just below 1.0 must succeed; 1.0 exactly is dropped by RemoteInput.
        win_input.absolute(INPUT_OWNER, 0, 1.0 - 1e-6, 0.5);
        for &btn in &BUTTONS {
            win_input.button(INPUT_OWNER, btn, true);
            win_input.button(INPUT_OWNER, btn, false);
        }
        win_input.wheel(INPUT_OWNER, 60, -120);
        for code in [
            KeyCode::KeyA,
            KeyCode::Digit9,
            KeyCode::Enter,
            KeyCode::Space,
            KeyCode::Backspace,
            KeyCode::Escape,
            KeyCode::ControlLeft,
            KeyCode::ShiftLeft,
            KeyCode::AltLeft,
            KeyCode::SuperLeft,
            KeyCode::F12,
            KeyCode::ArrowDown,
        ] {
            let usage = winit_keycode_to_hid(code).unwrap();
            assert!(win_input.key(INPUT_OWNER, usage, true), "key down failed for {code:?}");
            assert!(win_input.key(INPUT_OWNER, usage, false), "key up failed for {code:?}");
        }

        let mut host_events = Vec::new();
        while let Ok(InputWork::Event(ev)) =
            tokio::time::timeout(Duration::from_millis(50), win_input.next()).await
        {
            let bytes = ev.event.encode();
            win_input.complete(&ev, Ok(()));
            let decoded = crate::protocol::input::decode(&bytes)
                .expect("valid INPUT frame")
                .expect("non-empty INPUT frame");
            let host_ev = host_wire::input(decoded)
                .expect("host wire parse")
                .expect("supported event");
            host_ev.validate().expect("host validation");
            host_events.push(host_ev);
        }
        assert!(matches!(
            host_events.first(),
            Some(HostEvent::Absolute { screen: Some(0), .. })
        ));
        let seen_buttons: Vec<(u8, bool)> = host_events
            .iter()
            .filter_map(|e| match *e {
                HostEvent::Button { button, down } => Some((button, down)),
                _ => None,
            })
            .collect();
        assert_eq!(
            seen_buttons,
            vec![
                (1, true), (1, false),
                (2, true), (2, false),
                (16, true), (16, false),
                (32, true), (32, false),
                (64, true), (64, false),
            ]
        );
        assert!(
            host_events
                .iter()
                .any(|e| matches!(e, HostEvent::Wheel { x: 60, y: -120 }))
        );
        let key_count = host_events
            .iter()
            .filter(|e| matches!(e, HostEvent::Key { .. }))
            .count();
        assert_eq!(key_count, 24, "expected 12 keys * (down+up)");

        // 4) Relative mouse mode roundtrip.
        win_input.enable(MouseMode::Remote, true).unwrap();
        win_input.confirm_neutral(win_input.activation_generation());
        assert!(win_input.relative_mode());
        win_input.relative(INPUT_OWNER, 12, -7);
        let InputWork::Event(ev) = win_input.next().await else {
            panic!("expected relative motion event");
        };
        let bytes = ev.event.encode();
        win_input.complete(&ev, Ok(()));
        let decoded = crate::protocol::input::decode(&bytes).unwrap().unwrap();
        assert_eq!(
            host_wire::input(decoded).unwrap(),
            Some(HostEvent::Relative { x: 12, y: -7 })
        );
    }
}
