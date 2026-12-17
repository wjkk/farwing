//! Native macOS Viewer (Controller):
//! - Direct TLS 1.3 or Farwing Server signaling + WebRTC `NativePeer`
//! - Dedicated Apple VideoToolbox hardware H.264 / HEVC decode thread
//! - Zero-copy `CVPixelBuffer` -> `CVMetalTextureCache` -> SDR / EDR `CAMetalLayer` presenter
//! - `winit` + `egui-winit` HUD & physical HID keyboard / mouse / wheel input capture
#[path = "viewer_panels.rs"]
mod viewer_panels;
#[path = "viewer_transfer.rs"]
mod viewer_transfer;
#[path = "viewer_ports.rs"]
mod viewer_ports;

use crate::features::{file_transfer, port_mapping};

use super::{
    capture::CvPixelBuffer,
    decoder::VideoToolboxDecoder,
    tr,
    keymap::map_macos_key_for_remote,
    metal_view::MetalPresenter,
    unlock::{self, UnlockCredential},
    viewer_annotation::{self, Gesture, Tools},
};
use crate::account::api::Purpose;
use crate::account::client::AuthenticatedClient;
use crate::diagnostics::performance::{PerformanceMonitor, RenderedFrameTiming};
use crate::features::remote_input::{BUTTONS, MouseMode, RemoteInput, SystemCommand};
use crate::features::stream_control::{self, StreamControlHandle, StreamQuality};
use crate::features::viewing_settings::{
    DevicePreferences, PreferenceWriter, SavedDisplay, SavedInputOverrides, ViewingSettingsStore,
};
use crate::media::decoder_result::VideoDecodeResult;
use crate::media::{CodecPreference, ConnectionMediaOptions, LocalDisplayInfo, VideoCodec};
use crate::transport::direct::{self, client::Auth};
use crate::transport::rtc::{
    EncodedVideoFrame, FrameSenderTiming, MediaKind, NativePeer, RtpForwardConfig,
    RtpForwarder, VideoFrameSink, VideoTrackSource,
};
use crate::transport::signal::{NegotiationEvent, SignalRole, SignalSession};
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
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
    keyboard::{KeyCode, PhysicalKey},
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{CursorIcon, Window, WindowAttributes, WindowId, WindowLevel},
};

const INPUT_OWNER: u64 = 1;

#[derive(Clone, Copy)]
pub(super) struct ViewerDefaults {
    pub swap_cmd_ctrl: bool,
    pub invert_scroll: bool,
    pub relative_mouse: bool,
    pub codec: CodecPreference,
    pub quality: StreamQuality,
}

impl Default for ViewerDefaults {
    fn default() -> Self {
        Self {
            swap_cmd_ctrl: true,
            invert_scroll: false,
            relative_mouse: false,
            codec: CodecPreference::Auto,
            quality: StreamQuality::Auto,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ConnectTarget {
    Direct {
        address: String,
        expected: Option<String>,
        code: Option<String>,
        ask: bool,
    },
    #[cfg(feature = "desktop")]
    Assist {
        request: crate::account::assist::AssistRequest,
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
            #[cfg(feature = "desktop")]
            Self::Assist { request, .. } => request.target.clone(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ViewerDrawer {
    None,
    Annotation,
    Display,
    Audio,
    Unlock,
    Files,
    Ports,
    Clipboard,
}

impl ViewerDrawer {
    fn accepts_text(self) -> bool {
        matches!(self, Self::Display | Self::Unlock | Self::Files | Self::Ports)
    }
}

enum ViewerCommand {
    SwitchScreen(i32),
    OpenPopout {
        screen: i32,
        window: WindowId,
        state: Arc<Mutex<SharedVideoState>>,
        ready: oneshot::Sender<Result<DecodeWorker>>,
    },
    ClosePopout(i32),
}

pub(crate) struct SharedVideoState {
    generation: u64,
    commands: Option<mpsc::UnboundedSender<ViewerCommand>>,
    perf: Option<PerformanceMonitor>,
    latest: Option<CvPixelBuffer>,
    frames_decoded: u64,
    status_line: String,
    error: Option<String>,
    host_name: String,
    host_device_id: String,
    host_platform: String,
    route_details: String,
    hud_notice: Option<(String, Instant)>,
    stream_control: Option<StreamControlHandle>,
    viewing_store: Option<ViewingSettingsStore>,
    saved_displays: std::collections::BTreeMap<i32, SavedDisplay>,
    saved_input_overrides: Option<SavedInputOverrides>,
    files: Option<file_transfer::service::Handle>,
    ports: Option<port_mapping::service::Handle>,
    track_index: i32,
}

impl Default for SharedVideoState {
    fn default() -> Self {
        Self {
            generation: 0,
            commands: None,
            perf: None,
            latest: None,
            frames_decoded: 0,
            status_line: tr("正在连接…", "Connecting…").to_owned(),
            error: None,
            host_name: String::new(),
            host_device_id: String::new(),
            host_platform: String::new(),
            route_details: String::new(),
            hud_notice: None,
            stream_control: None,
            viewing_store: None,
            saved_displays: std::collections::BTreeMap::new(),
            saved_input_overrides: None,
            files: None,
            ports: None,
            track_index: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ViewerEvent {
    Wake,
    Popout(WindowId),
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

/// Install Farwing's shared bundled Latin/icon fonts plus aligned macOS system CJK font into `egui`.
///
/// Farwing builds `egui` with `default-features = false`, so a fresh `egui::Context`
/// starts with zero fonts until fonts are explicitly installed.
pub(crate) fn install_macos_fonts(ctx: &egui::Context) -> bool {
    crate::ui::fonts::install(ctx);
    crate::ui::theme::configure(ctx);
    crate::ui::fonts::has_system_cjk()
}

struct EstablishedSession {
    peer: Arc<NativePeer>,
    forwarder: crate::transport::rtc::RtpForwarder,
    signal_shutdown: oneshot::Sender<()>,
    signal_task: tokio::task::JoinHandle<Result<()>>,
    _account_guard: Option<Arc<AuthenticatedClient>>,
    _mouse_repaint: Arc<dyn Fn() + Send + Sync>,
    preference_writer: Option<PreferenceWriter>,
    local_preference_writer: Option<PreferenceWriter>,
}

/// Establish a controller WebRTC session (direct or server) and return the active peer + forwarder.
async fn establish_controller_session(
    target: ConnectTarget,
    defaults: ViewerDefaults,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
) -> Result<EstablishedSession> {
    let display_info =
        super::display::detect_local_display().unwrap_or(LocalDisplayInfo::FALLBACK);
    let options = ConnectionMediaOptions {
        codec: defaults.codec,
        ..Default::default()
    };
    let mut profile = options.resolve(display_info)?;
    let visit = uuid::Uuid::new_v4().to_string();

    let (mut signal, local_identity, host_name, host_device_id, host_platform, feature_policy, account_guard) =
        match target {
            ConnectTarget::Direct { address, code, ask, expected } => {
                set_status(&state, &proxy, format!("{} {address}…", tr("正在直连", "Connecting directly to")));
                let request = crate::session::controller::DirectRequest::parse(&address, code, ask)?;
                let local = direct::local_device()?;
                let auth = request.auth;
                let by_key = matches!(auth, Auth::Key);
                let connect = |method| {
                    direct::client::connect(&request.target, &local, method, expected.as_deref(), &cancel)
                };
                let connected = match connect(auth).await {
                    Err(error) if by_key && crate::account::api::failure_code(&error)
                        == Some(crate::account::api::ErrorCode::Forbidden) => {
                        connect(Auth::Code(None)).await?
                    }
                    result => result?,
                };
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
            #[cfg(feature = "desktop")]
            ConnectTarget::Assist { mut request, ask } => {
                use farwing_client_core::session::controller::assist::AssistConnection;
                set_status(&state, &proxy, tr("正在请求连接…", "Requesting access…").to_owned());
                let client = Arc::new(
                    AuthenticatedClient::from_saved_session()
                        .or_else(|_| AuthenticatedClient::guest_with_runtime())?,
                );
                if ask {
                    client.ready().await?;
                    request.pending = Some(client.assist_join(&request.target, Vec::new(), true).await?);
                }
                let (mut assist, controller) =
                    AssistConnection::resolve(&*client, request, None).await?;
                let joined = assist.join(
                    &*client,
                    &controller,
                    &visit,
                    None,
                    &cancel,
                    &direct::client::ProfileHistory,
                ).await?;
                let signal = SignalSession::connect_cancellable(
                    joined.ticket, SignalRole::Controller, &cancel,
                ).await?;
                let policy = client.feature_catalog().policy(&joined.host.device_id);
                let local = crate::transport::signal::identity::Local {
                    identity: direct::local_device()?.identity,
                    pake: joined.pake_key,
                };
                (
                    signal,
                    local,
                    joined.host.alias,
                    joined.host.device_id,
                    Some(joined.host.platform),
                    policy,
                    Some(client),
                )
            }
            ConnectTarget::Server { device_query } => {
                set_status(&state, &proxy, format!("{} {device_query}…", tr("正在通过服务器查找", "Looking up")));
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
                    .with_context(|| format!("{} {device_query}", tr("未找到账号设备", "Account device not found")))?
                    .clone();
                set_status(&state, &proxy, format!("{} ({})…", tr("正在请求信令票据", "Requesting a session ticket"), matched.alias));
                let ticket = client
                    .join_device(&matched.device_id, Purpose::Desktop, false, &visit)
                    .await?;
                let signal = SignalSession::connect_cancellable(ticket, SignalRole::Controller, &cancel).await?;
                let policy = client.feature_catalog().policy(&matched.device_id);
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
                    policy,
                    Some(client),
                )
            }
        };

    {
        let mut s = lock_state(&state);
        s.host_name = host_name.clone();
        s.host_device_id = host_device_id.clone();
        s.host_platform = host_platform.map(|os| os.as_str().to_string()).unwrap_or_default();
    }
    let viewing_store = match &account_guard {
        Some(client) => client.viewing_settings_store(&host_device_id).ok(),
        None => ViewingSettingsStore::new("direct", &host_device_id).ok(),
    };
    let saved_device = match &viewing_store {
        Some(store) => store.load_device().await.ok(),
        None => None,
    };
    if !options.codec.restricted()
        && let Some(codec) = saved_device.and_then(|d| d.codec)
    {
        profile.codec = codec;
    }
    let saved_stream = match &viewing_store {
        Some(store) => store.load().await.ok().flatten(),
        None => None,
    };
    let settings = match saved_stream {
        Some(saved) => saved,
        None => {
            let mut s = stream_control::default_settings(profile);
            s.quality = defaults.quality;
            s
        }
    };
    profile.stream_fps = settings.frame_rate.value(display_info);
    profile.decoder_fps_cap = display_info.refresh_hz.max(profile.stream_fps);
    let mut preferences = stream_control::saved_preferences(settings);
    preferences.device = Some(saved_device.unwrap_or_else(DevicePreferences::default));
    let mut saved_displays = match &viewing_store {
        Some(store) => store.load_displays().await.unwrap_or_default(),
        None => std::collections::BTreeMap::new(),
    };
    if saved_displays.is_empty()
        && account_guard.is_some()
        && let Ok(direct_store) = ViewingSettingsStore::new("direct", &host_device_id)
    {
        saved_displays = direct_store.load_displays().await.unwrap_or_default();
    }
    let saved_input_overrides = match &viewing_store {
        Some(store) => store.load_input_overrides().await.ok().flatten(),
        None => None,
    };
    {
        let mut s = lock_state(&state);
        s.viewing_store = viewing_store.clone();
        s.saved_displays = saved_displays;
        s.saved_input_overrides = saved_input_overrides;
    }
    set_status(&state, &proxy, format!("{} {host_name}…", tr("已认证，正在协商编解码", "Authenticated. Negotiating codecs with")));

    let decoders = super::decoder::detect_macos_decoder_support(profile);
    let start = crate::session::negotiation::build_session_start(
        &local_identity.identity.device_id,
        &decoders,
        profile,
        Some(preferences),
        crate::session::negotiation::ControlPurpose::Viewing,
        &visit,
    )?;
    let control = signal
        .start_controller(local_identity, start)
        .await
        .context("session.start handshake failed")?;
    let transport = control.transport(options.transport);
    let peer = Arc::new(
        crate::session::controller::connect_peer(control.ice_servers.clone(), transport, profile)
            .await
            .context("create WebRTC NativePeer")?,
    );

    let sc = peer.stream_control_handle();
    let mouse_proxy = proxy.clone();
    let _mouse_repaint = sc.mouse().subscribe(move || {
        let _ = mouse_proxy.send_event(ViewerEvent::Wake);
    });
    sc.set_feature_policy(feature_policy);
    sc.set_offer(&control.offer);
    sc.restore_preferences(preferences)?;
    sc.set_viewing_enabled(true);
    sc.mouse().set_host_input_allowed(true);
    if let Some(platform) = host_platform {
        sc.mouse().set_keyboard_platform(platform);
    }
    let audio = match &viewing_store {
        Some(store) => store.load_audio().await.ok().flatten(),
        None => None,
    }
    .unwrap_or(crate::media::audio::AudioSettings {
        volume: 100,
        muted: false,
    });
    sc.audio().set_settings(audio);
    let (preference_writer, local_preference_writer) = if let Some(store) = viewing_store {
        let stream_writer = store.clone().bind(sc.clone());
        store.restore_device(&sc).await;
        if let Ok(quality) = store.load_microphone().await {
            let _ = sc.microphone().set_quality(quality);
        }
        (Some(stream_writer), Some(store.bind_local_preferences(sc.clone())))
    } else {
        (None, None)
    };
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

    set_status(&state, &proxy, format!("{} {host_name}…", tr("正在建立 WebRTC 连接", "Connecting via WebRTC to")));
    let neg_state = Arc::clone(&state);
    let neg_proxy = proxy.clone();
    let neg_progress = |ev: NegotiationEvent| match ev {
        NegotiationEvent::OfferSent => {
            set_status(&neg_state, &neg_proxy, tr("已发送 SDP Offer，等待远端回应…", "SDP offer sent, waiting for a reply…"));
        }
        NegotiationEvent::LocalCandidateSent { count: 1 } => {
            set_status(&neg_state, &neg_proxy, tr("正在交换 ICE 网络候选地址…", "Exchanging ICE candidates…"));
        }
        NegotiationEvent::AnswerInstalled => {
            set_status(&neg_state, &neg_proxy, tr("已收到远端 Answer，正在打通 UDP/DTLS…", "SDP answer received, connecting via UDP/DTLS…"));
        }
        NegotiationEvent::RemoteCandidateInstalled { count: 1 } => {
            set_status(&neg_state, &neg_proxy, tr("已收到远端 ICE 候选地址，正在连通媒体路径…", "Connecting media via remote ICE candidates…"));
        }
        NegotiationEvent::Connected => {
            set_status(&neg_state, &neg_proxy, tr("WebRTC 媒体链路已连通！", "WebRTC media connected"));
        }
        _ => {}
    };

    signal
        .negotiate(&control, &*peer, Some(&neg_progress))
        .await
        .context("WebRTC SDP/ICE negotiation failed")?;

    let route = peer.selected_route_details().await.unwrap_or_default();
    sc.network_control().connected(true);
    sc.annotation_register(INPUT_OWNER);

    {
        let mut s = lock_state(&state);
        s.route_details = route.clone();
        s.generation += 1;
        s.perf = Some(peer.performance_monitor());
        s.stream_control = Some(sc);
    }
    set_status(
        &state,
        &proxy,
        if route.is_empty() {
            format!("{host_name} · {}", tr("已连接，等待视频流…", "Connected, waiting for video…"))
        } else {
            format!("{host_name} ({route}) · {}", tr("已连接，等待视频流…", "Connected, waiting for video…"))
        },
    );

    let (signal_shutdown, signal_shutdown_rx) = oneshot::channel();
    let signal_peer = Arc::clone(&peer);
    let signal_task = tokio::spawn(signal.keep_alive(
        signal_shutdown_rx,
        signal_peer,
        control,
    ));

    Ok(EstablishedSession {
        peer,
        forwarder,
        signal_shutdown,
        signal_task,
        _account_guard: account_guard,
        _mouse_repaint,
        preference_writer,
        local_preference_writer,
    })
}

// The macOS viewer publishes the decoded surface directly to the Metal presenter.
fn record_frame_timing(
    perf: &PerformanceMonitor,
    decoded_at: Instant,
    (width, height): (u32, u32),
    keyframe: bool,
    elapsed: Duration,
    sender: FrameSenderTiming,
) {
    perf.record_decoded_frame(decoded_at, width, height, keyframe, elapsed);
    perf.record_rendered_frame(RenderedFrameTiming {
        width,
        height,
        decoded_at,
        is_new_picture: Some(true),
        local: elapsed,
        assembly: Duration::ZERO,
        input_queue: Duration::ZERO,
        decode_pipeline: elapsed,
        surface_transfer: Duration::ZERO,
        present_wait: Duration::ZERO,
        render_queue: Duration::ZERO,
        sender_capture_at: sender.capture_at,
        sender_capture: sender.capture_delay,
        sender_encode: sender.encode_delay,
        sender_pacer: sender.pacer_delay,
        sender_total: sender.sending_delay,
        transport: sender.transport_delay,
    });
}

struct DecodeWorker {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    finished: oneshot::Receiver<Result<()>>,
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

async fn spawn_decode_worker(
    track: &VideoTrackSource,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
    wake_event: ViewerEvent,
) -> Result<DecodeWorker> {
    let (sender, mut rx) = mpsc::unbounded_channel::<EncodedVideoFrame>();
    let (done, finished) = oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    // The peer's session snapshot delegates media counters to its active track.
    let perf = track.performance.clone();
    let handle = std::thread::Builder::new()
        .name("macos-vt-decode".into())
        .spawn(move || {
            let mut decoder = None::<VideoToolboxDecoder>;
            let mut first_picture = true;
            while !stopping.load(Ordering::Acquire) {
                let frame = match rx.try_recv() {
                    Ok(frame) => frame,
                    Err(mpsc::error::TryRecvError::Empty) => {
                        // VideoFrameSink unparks this thread on every enqueue.
                        std::thread::park();
                        continue;
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                };
                // A codec preference change can take effect on the same RTP track.
                if decoder.as_ref().is_none_or(|d| d.codec() != frame.codec) {
                    match VideoToolboxDecoder::new(frame.codec) {
                        Ok(next) => decoder = Some(next),
                        Err(err) => {
                            let _ = done.send(Err(err.context("VideoToolbox 解码器初始化失败")));
                            return;
                        }
                    }
                    first_picture = true;
                    perf.set_video_codec(match frame.codec {
                        VideoCodec::H264 => "H.264",
                        VideoCodec::H265 => "HEVC",
                        VideoCodec::Av1 => "AV1",
                    });
                }
                let decoder = decoder.as_mut().expect("initialized above");
                let timer = frame.completion.timer();
                match decoder.decode_annex_b(&frame.data, i64::from(frame.rtp_timestamp)) {
                    Ok(Some(pb)) => {
                        let decoded_at = Instant::now();
                        let elapsed = decoded_at.duration_since(timer.submitted_at);
                        if first_picture {
                            perf.set_decoder(if decoder.is_hardware() {
                                "Apple VideoToolbox 硬件"
                            } else {
                                "Apple VideoToolbox 软件"
                            });
                            first_picture = false;
                        }
                        record_frame_timing(
                            &perf,
                            decoded_at,
                            (pb.width, pb.height),
                            frame.keyframe,
                            elapsed,
                            frame.sender_timing,
                        );
                        frame.completion.complete(VideoDecodeResult::Decoded);
                        timer.finish(decoded_at);
                        {
                            let mut s = lock_state(&state);
                            s.latest = Some(pb);
                            s.frames_decoded += 1;
                            s.status_line.clear();
                            if let Some(sc) = &s.stream_control
                                && let Some((id, _, _)) = sc.mouse_screen(s.track_index)
                            {
                                sc.topology_frame_presented(id, frame.received_at);
                            }
                        }
                        let _ = proxy.send_event(wake_event.clone());
                    }
                    Ok(None) => frame.completion.complete(VideoDecodeResult::Decoded),
                    Err(error) => {
                        tracing::warn!(%error, "VideoToolbox decode error; requesting keyframe");
                        frame
                            .completion
                            .complete(VideoDecodeResult::RequestKeyframe);
                    }
                }
            }
            let _ = done.send(Ok(()));
        })
        .context("spawn macOS VideoToolbox decode thread")?;
    let wake = handle.thread().clone();
    let worker = DecodeWorker {
        stop,
        handle: Some(handle),
        finished,
    };
    track
        .add_sink(VideoFrameSink::Unbounded { sender, wake })
        .await;
    Ok(worker)
}

/// Active remote desktop viewer session, usable both standalone (`Farwing connect`)
/// and embedded inside the native macOS Control Center (`Farwing gui`).
pub(crate) struct ActiveViewer {
    target: ConnectTarget,
    proxy: EventLoopProxy<ViewerEvent>,
    state: Arc<Mutex<SharedVideoState>>,
    cancel: CancellationToken,
    bg_thread: Option<std::thread::JoinHandle<()>>,
    input: WindowInput,
    tools: Tools,
    secondary: HashMap<WindowId, SecondaryWindow>,
    popout_request: Option<i32>,
    mini_restore: Option<LogicalSize<f64>>,
    top_inset_px: f32,
    hud_expanded: bool,
    controlling: bool,
    auto_control_pending: bool,
    relative_mouse: bool,
    swap_cmd_ctrl: bool,
    invert_scroll: bool,
    defaults: ViewerDefaults,
    auto_display_restored: HashMap<i32, (bool, bool)>,
    auto_virtual_display: bool,
    auto_virtual_attempted: bool,
    user_exited_virtual: bool,
    manual_resolution_locked: bool,
    last_auto_fit_size: Option<(u32, u32)>,
    pending_fit_size: Option<((u32, u32), Instant)>,
    generation: u64,
    topology_sequence: Option<i64>,
    last_remote_notice_seq: u64,
    last_mouse_error: Option<String>,
    auto_unlock_attempted: bool,
    unlock_in_progress: Arc<AtomicBool>,
    drawer: ViewerDrawer,
    transfer: viewer_transfer::TransferDrawer,
    ports: viewer_ports::PortsDrawer,
    hovering_files: bool,
    pulling_clipboard: Option<oneshot::Receiver<Result<usize>>>,
    perf_overlay_open: bool,
    custom_resolution: (String, String),
    custom_bitrate: u32,
    unlock_password_input: String,
    unlock_auto_enabled: bool,
    unlock_cache: Option<(String, Option<UnlockCredential>)>,
    last_frame_count: u64,
}

impl ActiveViewer {
    pub(crate) fn start(target: ConnectTarget, proxy: EventLoopProxy<ViewerEvent>) -> Result<Self> {
        Self::start_with_defaults(target, proxy, ViewerDefaults::default())
    }

    pub(super) fn start_with_defaults(
        target: ConnectTarget,
        proxy: EventLoopProxy<ViewerEvent>,
        defaults: ViewerDefaults,
    ) -> Result<Self> {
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
                        defaults,
                        bg_cancel.clone(),
                        Arc::clone(&bg_state),
                        bg_proxy.clone(),
                    )
                    .await;
                    if let Err(error) = res
                        && !bg_cancel.is_cancelled()
                    {
                        let msg = format!("{} · {error:#}", tr("连接失败", "Connection failed"));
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
            input: WindowInput::new(INPUT_OWNER),
            tools: Tools::default(),
            secondary: HashMap::new(),
            popout_request: None,
            mini_restore: None,
            top_inset_px: 0.0,
            hud_expanded: false,
            controlling: false,
            auto_control_pending: true,
            relative_mouse: defaults.relative_mouse,
            swap_cmd_ctrl: defaults.swap_cmd_ctrl,
            invert_scroll: defaults.invert_scroll,
            defaults,
            auto_display_restored: HashMap::new(),
            auto_virtual_display: true,
            auto_virtual_attempted: false,
            user_exited_virtual: false,
            manual_resolution_locked: false,
            last_auto_fit_size: None,
            pending_fit_size: None,
            generation: 0,
            topology_sequence: None,
            last_remote_notice_seq: 0,
            last_mouse_error: None,
            auto_unlock_attempted: false,
            unlock_in_progress: Arc::new(AtomicBool::new(false)),
            drawer: ViewerDrawer::None,
            transfer: Default::default(),
            ports: Default::default(),
            hovering_files: false,
            pulling_clipboard: None,
            perf_overlay_open: false,
            custom_resolution: Default::default(),
            custom_bitrate: 1,
            unlock_password_input: String::new(),
            unlock_auto_enabled: true,
            unlock_cache: None,
            last_frame_count: 0,
        })
    }

    pub(crate) fn target(&self) -> &ConnectTarget {
        &self.target
    }

    pub(super) fn connection_result(&self) -> Option<(&'static str, String, String, String)> {
        let state = lock_state(&self.state);
        let outcome = if state.generation > 0 {
            "connected"
        } else if state.error.is_some() {
            "failed"
        } else {
            return None;
        };
        Some((outcome, state.host_name.clone(), state.host_device_id.clone(), state.host_platform.clone()))
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(crate) fn stop_async(mut self) {
        self.secondary.clear();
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

    pub(crate) fn sync_cursor(&self, win: &Window) {
        if let Some((sc, _)) = self.current_screen_id() {
            self.input.sync_cursor(win, &sc);
        }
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

    pub(crate) fn skip_pointer_repaint(&self, event: &WindowEvent, consumed: bool) -> bool {
        !consumed
            && self.drawer == ViewerDrawer::None
            && matches!(event, WindowEvent::CursorMoved { position, .. } if position.y > f64::from(self.top_inset_px))
            && self.is_streaming()
    }

    pub(crate) fn refresh_interval(&self) -> Duration {
        if self.current_screen_id().is_some_and(|(sc, _)| {
            let snap = sc.annotation_snapshot();
            snap.enabled || snap.busy || sc.participants().next_frame().is_some()
                || sc.participants().pointer_retry().is_some()
        }) {
            return Duration::from_millis(16);
        }
        if self.current_screen_id().is_some_and(|(sc, _)| {
            sc.mouse().transport_recovering() || sc.mouse().waiting_for_neutral()
        }) {
            return Duration::from_millis(50);
        }
        if matches!(self.drawer, ViewerDrawer::Audio | ViewerDrawer::Files | ViewerDrawer::Ports)
            || self.pulling_clipboard.is_some()
            || self.pending_fit_size.is_some()
            || self.perf_overlay_open
            || lock_state(&self.state).hud_notice.is_some()
        {
            Duration::from_millis(150)
        } else {
            Duration::from_millis(500)
        }
    }

    pub(super) fn restore_window(&mut self, win: &Window, embedded: bool) {
        win.set_window_level(WindowLevel::Normal);
        if let Some(size) = self.mini_restore.take() {
            if embedded {
                win.set_min_inner_size(Some(super::CONTROL_CENTER_MIN));
            }
            let _ = win.request_inner_size(size);
        }
    }

    fn toggle_mini(&mut self, win: &Window, embedded: bool) {
        if self.mini_restore.is_some() {
            self.restore_window(win, embedded);
            return;
        }
        self.mini_restore = Some(win.inner_size().to_logical(win.scale_factor()));
        if win.fullscreen().is_some() {
            win.set_fullscreen(None);
        }
        win.set_min_inner_size(None::<LogicalSize<f64>>);
        win.set_window_level(WindowLevel::AlwaysOnTop);
        let _ = win.request_inner_size(LogicalSize::new(480., 300.));
        self.hud_expanded = false;
        self.drawer = ViewerDrawer::None;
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
            #[cfg(feature = "desktop")]
            ConnectTarget::Assist { request, .. } => unlock::server_target_key(&request.target),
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
        let generation = self.generation;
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
                let mut state = lock_state(&state);
                if state.generation != generation || state.stream_control.is_none() {
                    return;
                }
                state.hud_notice = Some((notice, Instant::now() + Duration::from_secs(5)));
                let _ = proxy.send_event(ViewerEvent::Wake);
            });
        if let Err(error) = spawn {
            self.unlock_in_progress.store(false, Ordering::Release);
            self.set_hud_notice(format!("启动解锁线程失败：{error}"));
        }
    }

    fn maybe_auto_unlock(&mut self, controlling: bool, sc: Option<&StreamControlHandle>) {
        if self.auto_unlock_attempted || !controlling || self.drawer == ViewerDrawer::Unlock {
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
        if self.input.focused {
            self.input.confirm_neutral(sc.mouse());
        }
    }

    fn maybe_auto_enable_control(&mut self, has_frame: bool) {
        if !has_frame || !self.auto_control_pending || !self.input.focused {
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

    fn sync_control_state(&mut self, streaming: bool) -> bool {
        if let Some((sc, _)) = self.current_screen_id() {
            if streaming
                && self.input.focused
                && !self.drawer.accepts_text()
                && sc.mouse().transport_recovering()
                && let Err(error) = sc.restore_input_control()
            {
                sc.mouse().fail(error.to_string());
            }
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
            let generation = self.generation;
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
                    let mut state = lock_state(&state);
                    if state.generation != generation || state.stream_control.is_none() {
                        return;
                    }
                    state.hud_notice = Some((notice, Instant::now() + Duration::from_secs(4)));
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

    pub(crate) fn handle_file_event(&mut self, win: &Window, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::HoveredFile(_) => self.hovering_files = true,
            WindowEvent::HoveredFileCancelled => self.hovering_files = false,
            WindowEvent::DroppedFile(path) => {
                self.hovering_files = false;
                self.enqueue_drop_upload(vec![path.clone()]);
            }
            _ => return false,
        }
        win.request_redraw();
        true
    }

    pub(crate) fn handle_window_event(&mut self, win: &Window, event: &WindowEvent, consumed: bool) {
        // Clicking outside a floating viewer popover (on the remote video area) or pressing Escape
        // dismisses the popover without leaking the click into the remote desktop.
        if !matches!(self.drawer, ViewerDrawer::None | ViewerDrawer::Annotation) {
            let dismiss_click = !consumed
                && matches!(
                    event,
                    WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        ..
                    }
                )
                && self.input.position().is_some();
            let dismiss_esc = matches!(
                event,
                WindowEvent::KeyboardInput { event, .. }
                    if event.state == ElementState::Pressed
                        && matches!(event.physical_key, PhysicalKey::Code(KeyCode::Escape))
            );
            if dismiss_click || dismiss_esc {
                self.drawer = ViewerDrawer::None;
                self.input.overlay_block = None;
                win.request_redraw();
                return;
            }
        }
        if let Some((sc, screen)) = self.current_screen_id() {
            let result = self.input.handle(win, event, &sc, screen, InputOptions {
                consumed,
                block_keys: self.drawer.accepts_text(),
                swap_cmd_ctrl: self.swap_cmd_ctrl,
                invert_scroll: self.invert_scroll,
                tools: self.tools,
            });
            if let Err(error) = result {
                self.set_hud_notice(error.to_string());
            }
        } else if let WindowEvent::Focused(focused) = event {
            self.input.focused = *focused;
        }
    }

    pub(crate) fn handle_device_event(&mut self, event: &DeviceEvent) {
        let DeviceEvent::MouseMotion { delta: (dx, dy) } = event else { return };
        let Some((sc, _)) = self.current_screen_id() else { return };
        let focused = self.secondary.values().map(|w| &w.input)
            .find(|input| input.focused).unwrap_or(&self.input);
        if focused.position().is_some() && sc.mouse().relative_mode() && !sc.annotation_snapshot().enabled {
            sc.mouse().relative(focused.owner, dx.round() as i32, dy.round() as i32);
        }
    }
}

fn canvas_rect(win: &Window, frame: Option<&CvPixelBuffer>, inset: f32) -> egui::Rect {
    let Some(pb) = frame else {
        return egui::Rect::NOTHING;
    };
    let size = win.inner_size();
    let ([left, top, right, bottom], _) =
        super::metal_view::compute_video_rect(size.width, size.height, pb.width, pb.height, inset);
    let size = size.to_logical::<f32>(win.scale_factor());
    egui::Rect::from_min_max(
        egui::pos2(left * size.width, top * size.height),
        egui::pos2(right * size.width, bottom * size.height),
    )
}

struct InputOptions {
    consumed: bool,
    block_keys: bool,
    swap_cmd_ctrl: bool,
    invert_scroll: bool,
    tools: Tools,
}

struct WindowInput {
    owner: u64,
    focused: bool,
    canvas: egui::Rect,
    overlay_block: Option<egui::Rect>,
    pointer: Option<egui::Pos2>,
    pressed_buttons: u32,
    pressed_keys: HashMap<KeyCode, u32>,
    gesture: Option<Gesture>,
}

impl WindowInput {
    fn new(owner: u64) -> Self {
        Self {
            owner,
            focused: true,
            canvas: egui::Rect::NOTHING,
            overlay_block: None,
            pointer: None,
            pressed_buttons: 0,
            pressed_keys: HashMap::new(),
            gesture: None,
        }
    }

    fn position(&self) -> Option<egui::Pos2> {
        self.pointer.filter(|p| {
            self.focused
                && self.canvas.contains(*p)
                && p.y > self.canvas.top()
                && p.y < self.canvas.bottom()
                && p.x < self.canvas.right()
                && !self.overlay_block.is_some_and(|rect| rect.contains(*p))
        })
    }

    fn normalized(&self) -> Option<[f32; 2]> {
        let xy = (self.position()? - self.canvas.min) / self.canvas.size();
        Some([xy.x.min(1. - 1e-6), xy.y.min(1. - 1e-6)])
    }

    fn overlay(&mut self, ui: &egui::Ui, sc: &StreamControlHandle, screen: i32, rect: egui::Rect) {
        self.canvas = rect;
        if self
            .gesture
            .as_ref()
            .is_some_and(|g| !g.matches(screen, rect) || !sc.annotation_snapshot().enabled)
        {
            self.finish(sc, false);
        }
        self.share_pointer(sc, screen);
        if rect.is_positive() {
            viewer_annotation::paint(ui, sc, screen, rect);
        }
    }

    fn share_pointer(&self, sc: &StreamControlHandle, screen: i32) {
        if !self.focused {
            return;
        }
        if sc.share_pointer()
            && let Some(position) = self.normalized()
        {
            sc.send_pointer(screen, Some(position), None);
        } else if sc.participants().pointer_screen() == Some(screen) {
            sc.send_pointer(screen, None, None);
        }
    }

    fn sync_cursor(&self, win: &Window, sc: &StreamControlHandle) {
        let mut icon = CursorIcon::Default;
        let mut visible = true;
        if self.position().is_some() {
            if sc.annotation_snapshot().enabled {
                icon = CursorIcon::Crosshair;
            } else if sc.mouse().mode() == MouseMode::Local {
                if let Some(cursor) = sc.remote_cursor() {
                    icon = map_remote_cursor_icon(cursor.image.system_type);
                }
                visible = !sc.remote_cursor_hidden();
            }
        }
        win.set_cursor(icon);
        win.set_cursor_visible(visible);
    }

    fn confirm_neutral(&self, input: &RemoteInput) {
        if input.waiting_for_neutral() && self.pressed_buttons == 0 && self.pressed_keys.is_empty()
        {
            input.confirm_neutral(input.activation_generation());
        }
    }

    fn finish(&mut self, sc: &StreamControlHandle, commit: bool) {
        if let Some(gesture) = self.gesture.take() {
            gesture.finish(sc, self.owner, commit);
        }
    }

    fn handle(
        &mut self,
        win: &Window,
        event: &WindowEvent,
        sc: &StreamControlHandle,
        screen: i32,
        options: InputOptions,
    ) -> Result<()> {
        let input = sc.mouse();
        if self.focused && !options.block_keys && input.transport_recovering() {
            let _ = sc.restore_input_control();
        }
        if self.focused {
            self.confirm_neutral(input);
        }
        let active = input.mode() != MouseMode::View;
        match event {
            WindowEvent::Focused(focused) => {
                self.focused = *focused;
                if !*focused {
                    self.finish(sc, false);
                    self.pressed_buttons = 0;
                    self.pressed_keys.clear();
                    input.pause_owner(self.owner);
                    if sc.participants().pointer_screen() == Some(screen) {
                        sc.send_pointer(screen, None, None);
                    }
                }
                self.sync_cursor(win, sc);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer = None;
                self.sync_cursor(win, sc);
                self.share_pointer(sc, screen);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pos = position.to_logical::<f32>(win.scale_factor());
                self.pointer = Some(egui::pos2(pos.x, pos.y));
                self.sync_cursor(win, sc);
                self.share_pointer(sc, screen);
                if let Some(gesture) = &self.gesture {
                    if let Some(pos) = self.position()
                        && gesture.matches(screen, self.canvas)
                    {
                        win.request_redraw();
                        gesture.update(sc, self.owner, pos)?;
                    }
                } else if active
                    && !options.consumed
                    && !input.relative_mode()
                    && let Some([x, y]) = self.normalized()
                {
                    input.absolute(self.owner, screen, x.into(), y.into());
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = *state == ElementState::Pressed;
                if *button == MouseButton::Left
                    && (self.gesture.is_some() || sc.annotation_snapshot().enabled)
                {
                    win.request_redraw();
                    if !pressed {
                        self.finish(sc, true);
                    } else if let Some(pos) = self.position() {
                        self.gesture = Some(Gesture::begin(
                            sc,
                            self.owner,
                            screen,
                            options.tools,
                            self.canvas,
                            pos,
                        )?);
                    }
                    return Ok(());
                }
                let mask = match button {
                    MouseButton::Left => BUTTONS[0],
                    MouseButton::Right => BUTTONS[1],
                    MouseButton::Middle => BUTTONS[2],
                    MouseButton::Back => BUTTONS[3],
                    MouseButton::Forward => BUTTONS[4],
                    MouseButton::Other(_) => return Ok(()),
                };
                if pressed && (options.consumed || self.position().is_none()) {
                    return Ok(());
                }
                if !pressed && self.pressed_buttons & mask == 0 {
                    return Ok(());
                }
                if self.focused && sc.share_pointer() && (pressed || self.pressed_buttons & mask != 0) {
                    use crate::protocol::participants::{Click, button, phase};
                    let wire_button = match button {
                        MouseButton::Left => Some(button::LEFT),
                        MouseButton::Right => Some(button::RIGHT),
                        MouseButton::Middle => Some(button::MIDDLE),
                        _ => None,
                    };
                    if let Some(button) = wire_button {
                        let phase = if pressed { phase::DOWN } else { phase::UP };
                        sc.send_pointer(screen, self.normalized(), Some(Click { button, phase }));
                        win.request_redraw();
                    }
                }
                if pressed {
                    self.pressed_buttons |= mask;
                } else {
                    self.pressed_buttons &= !mask;
                }
                if active {
                    input.button(self.owner, mask, pressed);
                }
            }
            WindowEvent::MouseWheel { delta, .. }
                if !options.consumed && active && self.position().is_some() =>
            {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        ((x * 120.).round() as i32, (y * 120.).round() as i32)
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        ((pos.x * 3.).round() as i32, (pos.y * 3.).round() as i32)
                    }
                };
                let (dx, dy) = if options.invert_scroll {
                    (dx.saturating_neg(), dy.saturating_neg())
                } else {
                    (dx, dy)
                };
                if dx != 0 || dy != 0 {
                    input.wheel(self.owner, dx, dy);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return Ok(());
                };
                let allowed = active
                    && self.focused
                    && !options.block_keys
                    && (self.canvas.is_positive() || !options.consumed)
                    && (!event.repeat || self.pressed_keys.contains_key(&code));
                forward_key(
                    &mut self.pressed_keys,
                    input,
                    self.owner,
                    code,
                    event.state,
                    allowed,
                    options.swap_cmd_ctrl,
                );
            }
            _ => {}
        }
        Ok(())
    }
}

fn forward_key(
    pressed_keys: &mut HashMap<KeyCode, u32>,
    input: &RemoteInput,
    owner: u64,
    code: KeyCode,
    state: ElementState,
    forward_allowed: bool,
    swap_cmd_ctrl: bool,
) {
    if state == ElementState::Released {
        if let Some(usage) = pressed_keys.remove(&code) {
            input.key(owner, usage, false);
        }
    } else if forward_allowed {
        let usage = pressed_keys.get(&code).copied().or_else(|| {
            map_macos_key_for_remote(code, input.supports_system_commands(), swap_cmd_ctrl)
        });
        if let Some(usage) = usage
            && input.key(owner, usage, true)
        {
            pressed_keys.insert(code, usage);
        }
    }
}

pub(crate) fn map_remote_cursor_icon(system_type: i32) -> CursorIcon {
    match system_type {
        32513 => CursorIcon::Text,
        32514 => CursorIcon::Wait,
        32515 => CursorIcon::Crosshair,
        32642 => CursorIcon::NwseResize,
        32643 => CursorIcon::NeswResize,
        32644 => CursorIcon::EwResize,
        32645 => CursorIcon::NsResize,
        32646 => CursorIcon::Move,
        32648 => CursorIcon::NotAllowed,
        32649 => CursorIcon::Pointer,
        32650 => CursorIcon::Progress,
        32651 => CursorIcon::Help,
        _ => CursorIcon::Default,
    }
}

struct SecondaryWindow {
    presenter: MetalPresenter,
    win: Window,
    ctx: egui::Context,
    egui: egui_winit::State,
    input: WindowInput,
    screen: i32,
    sc: StreamControlHandle,
    commands: mpsc::UnboundedSender<ViewerCommand>,
    state: Arc<Mutex<SharedVideoState>>,
    ready: oneshot::Receiver<Result<DecodeWorker>>,
    worker: Option<DecodeWorker>,
    last_render: Instant,
}

impl SecondaryWindow {
    fn open(
        event_loop: &ActiveEventLoop,
        screen: i32,
        sc: StreamControlHandle,
        commands: mpsc::UnboundedSender<ViewerCommand>,
    ) -> Result<Self> {
        let win = event_loop.create_window(
            WindowAttributes::default()
                .with_title(format!("Farwing — {} #{screen}", tr("屏幕", "Screen")))
                .with_inner_size(LogicalSize::new(960., 600.)),
        )?;
        let RawWindowHandle::AppKit(handle) = win.window_handle()?.as_raw() else {
            bail!("无法获取 macOS NSView");
        };
        let size = win.inner_size();
        let scale = win.scale_factor() as f32;
        let presenter = unsafe {
            MetalPresenter::new(handle.ns_view.as_ptr(), size.width, size.height, scale)?
        };
        let ctx = egui::Context::default();
        install_macos_fonts(&ctx);
        let egui = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &win,
            Some(scale),
            None,
            None,
        );
        let state = Arc::new(Mutex::new(SharedVideoState {
            stream_control: Some(sc.clone()),
            ..Default::default()
        }));
        let (sender, ready) = oneshot::channel();
        commands
            .send(ViewerCommand::OpenPopout {
                screen,
                window: win.id(),
                state: state.clone(),
                ready: sender,
            })
            .map_err(|_| anyhow::anyhow!("视频连接已关闭"))?;
        let mut input = WindowInput::new(INPUT_OWNER + 1 + u64::from(screen as u32));
        input.focused = win.has_focus();
        sc.annotation_register(input.owner);
        win.request_redraw();
        Ok(Self {
            presenter,
            win,
            ctx,
            egui,
            input,
            screen,
            sc,
            commands,
            state,
            ready,
            worker: None,
            last_render: Instant::now(),
        })
    }

    fn poll(&mut self) -> Result<()> {
        use tokio::sync::oneshot::error::TryRecvError;
        if let Some(worker) = &mut self.worker {
            match worker.finished.try_recv() {
                Ok(result) => {
                    result?;
                    bail!("视频轨道已关闭");
                }
                Err(TryRecvError::Closed) => bail!("解码线程已退出"),
                Err(TryRecvError::Empty) => {}
            }
            let index = lock_state(&self.state).track_index;
            if self
                .sc
                .mouse_screen(index)
                .is_none_or(|(id, _, _)| id != self.screen)
            {
                bail!("远端屏幕已断开");
            }
        } else {
            match self.ready.try_recv() {
                Ok(worker) => self.worker = Some(worker?),
                Err(TryRecvError::Closed) => bail!("视频连接已关闭"),
                Err(TryRecvError::Empty) => {}
            }
        }
        Ok(())
    }

    fn render(&mut self) {
        self.last_render = Instant::now();
        let frame = lock_state(&self.state).latest.clone();
        let rect = canvas_rect(&self.win, frame.as_ref(), 0.);
        let raw = self.egui.take_egui_input(&self.win);
        let mut output = self.ctx.run_ui(raw, |ui| {
            self.input.overlay(ui, &self.sc, self.screen, rect);
            if frame.is_none() {
                ui.label(tr("等待首帧画面…", "Waiting for video…"));
            }
        });
        self.egui
            .handle_platform_output(&self.win, output.platform_output);
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.presenter.apply_textures_delta(&output.textures_delta);
        self.presenter.render(frame.as_ref(), &primitives, 0.);
        self.presenter.free_textures(&output.textures_delta.free);
        output.textures_delta.clear();
        self.input.sync_cursor(&self.win, &self.sc);
    }
}

impl Drop for SecondaryWindow {
    fn drop(&mut self) {
        self.sc.mouse().pause_owner(self.input.owner);
        self.sc.annotation_leave(self.input.owner);
        if self.input.focused {
            self.sc.send_pointer(self.screen, None, None);
        }
        let _ = self.commands.send(ViewerCommand::ClosePopout(self.screen));
    }
}

impl ActiveViewer {
    pub(super) fn update_popouts(&mut self, event_loop: &ActiveEventLoop) {
        if self.secondary.is_empty() && self.popout_request.is_none() {
            return;
        }
        let commands = lock_state(&self.state).commands.clone();
        let Some(commands) = commands else {
            self.secondary.clear();
            self.popout_request = None;
            return;
        };
        let mut failure = None;
        let refresh = self.refresh_interval();
        self.secondary.retain(|_, window| {
            if !window.commands.same_channel(&commands) {
                return false;
            }
            if let Err(error) = window.poll() {
                failure = Some(error);
                return false;
            }
            if window.last_render.elapsed() >= refresh {
                window.win.request_redraw();
            }
            true
        });
        if let Some(error) = failure {
            self.set_hud_notice(error.to_string());
        }
        let Some(screen) = self.popout_request.take() else {
            return;
        };
        if let Some(existing) = self.secondary.values().find(|w| w.screen == screen) {
            existing.win.focus_window();
            return;
        }
        if let Some((sc, _)) = self.current_screen_id() {
            match SecondaryWindow::open(event_loop, screen, sc, commands) {
                Ok(window) => {
                    self.secondary.insert(window.win.id(), window);
                }
                Err(error) => self.set_hud_notice(error.to_string()),
            }
        }
    }

    pub(super) fn redraw_popout(&self, id: WindowId) {
        if let Some(window) = self.secondary.get(&id) {
            window.win.request_redraw();
        }
    }

    pub(super) fn popout_event(&mut self, id: WindowId, event: &WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            self.secondary.remove(&id);
            return;
        }
        let Some(window) = self.secondary.get_mut(&id) else {
            return;
        };
        let response = window.egui.on_window_event(&window.win, event);
        match event {
            WindowEvent::RedrawRequested => window.render(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let size = window.win.inner_size();
                window
                    .presenter
                    .resize(size.width, size.height, window.win.scale_factor() as f32);
                window.win.request_redraw();
            }
            _ => {
                if response.repaint {
                    window.win.request_redraw();
                }
                if let Err(error) = window.input.handle(
                    &window.win,
                    event,
                    &window.sc,
                    window.screen,
                    InputOptions {
                        consumed: response.consumed,
                        block_keys: false,
                        swap_cmd_ctrl: self.swap_cmd_ctrl,
                        invert_scroll: self.invert_scroll,
                        tools: self.tools,
                    },
                ) {
                    self.set_hud_notice(error.to_string());
                }
            }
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

        let mut full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            if let Some(viewer) = self.viewer.as_mut() {
                action = viewer.draw_ui(ui, &win, false, frame.as_ref());
            }
        });

        egui_state.handle_platform_output(&win, full_output.platform_output);
        let primitives = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        presenter.apply_textures_delta(&full_output.textures_delta);
        let top_inset_px = self.viewer.as_ref().map_or(0.0, ActiveViewer::top_inset_px);
        presenter.render(frame.as_ref(), &primitives, top_inset_px);
        presenter.free_textures(&full_output.textures_delta.free);
        full_output.textures_delta.clear();
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.sync_cursor(&win);
        }

        if action == ViewerAction::Retry {
            if let Some(mut prev) = self.viewer.take() {
                prev.restore_window(&win, false);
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
        unsafe { super::webview_bridge::apply_unified_chrome(ns_view) };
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
            ViewerEvent::Popout(id) => {
                if let Some(viewer) = &self.viewer {
                    viewer.redraw_popout(id);
                }
            }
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
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().is_none_or(|win| win.id() != window_id) {
            if let Some(viewer) = &mut self.viewer {
                viewer.popout_event(window_id, &event);
            }
            return;
        }
        if self.viewer.as_ref().is_none_or(ActiveViewer::is_cancelled) {
            event_loop.exit();
            return;
        }
        if let (Some(win), Some(viewer)) = (self.window.as_ref(), self.viewer.as_mut())
            && viewer.handle_file_event(win, &event)
        {
            return;
        }
        let consumed = if let (Some(win), Some(egui_state)) =
            (self.window.as_ref(), self.egui_state.as_mut())
        {
            let resp = egui_state.on_window_event(win, &event);
            // egui-winit also marks RedrawRequested itself as needing repaint.
            if resp.repaint
                && !matches!(event, WindowEvent::RedrawRequested)
                && !self.viewer.as_ref().is_some_and(|viewer| {
                    viewer.skip_pointer_repaint(&event, resp.consumed)
                })
            {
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
        let Some(viewer) = self.viewer.as_mut().filter(|v| !v.is_cancelled()) else {
            event_loop.exit();
            return;
        };
        viewer.update_popouts(event_loop);
        let refresh = viewer.refresh_interval();
        if viewer.poll_new_frame() || self.last_hud_refresh.elapsed() >= refresh {
            self.last_hud_refresh = Instant::now();
            if let Some(win) = &self.window {
                win.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + refresh));
    }
}

/// Launch the native macOS Farwing Viewer window (must run on the macOS main thread).
pub fn run_viewer_window(target: ConnectTarget) -> Result<()> {
    crate::i18n::init();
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

const RECONNECT_SECONDS: [u64; 5] = [1, 2, 3, 5, 5];

pub(crate) fn should_auto_reconnect(
    ever_connected: bool,
    err_msg: Option<&str>,
    attempt: u32,
) -> bool {
    if !ever_connected || attempt >= RECONNECT_SECONDS.len() as u32 {
        return false;
    }
    let message = err_msg.unwrap_or_default().to_ascii_lowercase();
    ![
        "拒绝",
        "密码",
        "访问码",
        "未授权",
        "未同意",
        "认证失败",
        "denied",
        "declined",
        "didn't authorize",
        "unauthorized",
        "rejected",
        "forbidden",
        "not authorized",
        "authentication failed",
        "password",
        "access code",
    ]
    .iter()
    .any(|reason| message.contains(reason))
}

async fn run_viewer_session(
    target: ConnectTarget,
    defaults: ViewerDefaults,
    cancel: CancellationToken,
    state: Arc<Mutex<SharedVideoState>>,
    proxy: EventLoopProxy<ViewerEvent>,
) -> Result<()> {
    let mut ever_connected = false;
    let mut attempt = 0;
    loop {
        let session = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            session = establish_controller_session(
                target.clone(), defaults, cancel.clone(), state.clone(), proxy.clone(),
            ) => session,
        };
        let result = match session {
            Ok(EstablishedSession {
                peer,
                mut forwarder,
                signal_shutdown: shutdown,
                mut signal_task,
                _account_guard,
                _mouse_repaint,
                mut preference_writer,
                mut local_preference_writer,
            }) => {
                ever_connected = true;
                let session_stop = cancel.child_token();
                let host = lock_state(&state).host_device_id.clone();
                let sc = peer.stream_control_handle();
                let (files, files_task) = file_transfer::service::on_transport(
                    sc.file_transfer().clone(), host.clone(), session_stop.child_token(),
                );
                let (ports, ports_task) = port_mapping::service::on_transport(
                    peer.port_mapping(), host, session_stop.child_token(),
                );
                {
                    let mut shared = lock_state(&state);
                    shared.files = Some(files);
                    shared.ports = Some(ports);
                }
                // Dropping run_video stops and joins its decoder, including during a switch.
                let (result, signaling_ended) = tokio::select! {
                    _ = cancel.cancelled() => (Ok(()), false),
                    result = run_video(&peer, &mut forwarder, &state, &proxy) => (result, false),
                    result = &mut signal_task => (result.context("信令任务异常").and_then(|r| r), true),
                };
                sc.annotation_leave(INPUT_OWNER);
                lock_state(&state).commands = None;
                let _ = proxy.send_event(ViewerEvent::Wake);
                session_stop.cancel();
                drop(forwarder);
                // keep_alive closes the peer before returning. Never poll a completed task twice.
                if !signaling_ended {
                    let _ = shutdown.send(());
                    let _ = signal_task.await;
                }
                // Finish old listeners, preference writes and partial-file writes before another session starts.
                let pref_flush = async {
                    if let Some(writer) = preference_writer.as_mut() {
                        writer.finish().await;
                    }
                    if let Some(writer) = local_preference_writer.as_mut() {
                        writer.finish().await;
                    }
                };
                let _ = tokio::join!(ports_task, files_task, pref_flush);
                result
            }
            Err(error) => Err(error),
        };
        let streamed_frames = {
            let mut s = lock_state(&state);
            let decoded = s.frames_decoded;
            *s = SharedVideoState {
                generation: s.generation,
                ..Default::default()
            };
            decoded
        };
        if streamed_frames > 0 {
            attempt = 0;
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        let message = result.as_ref().err().map(|error| format!("{error:#}"));
        if !should_auto_reconnect(ever_connected, message.as_deref(), attempt) {
            result?;
            bail!("{}", tr("远端连接已断开", "Disconnected"));
        }
        let delay = Duration::from_secs(RECONNECT_SECONDS[attempt as usize]);
        attempt += 1;
        set_status(
            &state,
            &proxy,
            format!("{} ({attempt}/5)…", tr("正在自动重连", "Reconnecting")),
        );
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

async fn capture_screen(
    sc: &StreamControlHandle,
    peer: &NativePeer,
    screen_id: i32,
) -> Result<Arc<VideoTrackSource>> {
    sc.set_screen_capture(screen_id, true).await?;
    // Capture answers update the display map. RTP registration can arrive later.
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let snapshot = sc.snapshot();
            let screen = snapshot
                .screens
                .iter()
                .find(|screen| screen.id == screen_id)
                .context("远端屏幕已断开")?;
            if screen.video_track_index >= 0
                && let Some(track) = peer.video_tracks().get(screen.video_track_index)
            {
                return Ok(track);
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("等待远端屏幕视频超时")?
}

async fn run_video(
    peer: &NativePeer,
    forwarder: &mut RtpForwarder,
    state: &Arc<Mutex<SharedVideoState>>,
    proxy: &EventLoopProxy<ViewerEvent>,
) -> Result<()> {
    let sc = peer.stream_control_handle();
    let (sender, mut commands) = mpsc::unbounded_channel();
    lock_state(state).commands = Some(sender);
    let video = if let Some(track) = forwarder.selected_metadata() {
        track
    } else {
        loop {
            let track = forwarder
                .next_track()
                .await
                .context("主机未提供视频轨道即关闭了连接")?;
            if track.kind == MediaKind::Video {
                break track;
            }
        }
    };
    let index = video
        .id
        .strip_prefix("video_")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    let mut track = peer
        .video_tracks()
        .get(index)
        .context("未找到已注册的视频轨道")?;
    let mut worker = spawn_decode_worker(&track, state.clone(), proxy.clone(), ViewerEvent::Wake).await?;
    let mut popouts = HashMap::<i32, Arc<VideoTrackSource>>::new();
    let mut retire_screen = None;
    forwarder.start_audio();
    if let Err(error) = sc.audio().start() {
        tracing::warn!(%error, "macOS CoreAudio playback did not start; continuing video-only");
    }
    loop {
        let codec = match track.metadata.codec.to_ascii_lowercase() {
            value if value.contains("h265") || value.contains("hevc") => VideoCodec::H265,
            value if value.contains("h264") || value.contains("avc") => VideoCodec::H264,
            _ => bail!("暂不支持的视频编码：{}", track.metadata.codec),
        };
        peer.set_stream_video_stream(codec, track.index);
        lock_state(state).track_index = track.index;
        track.start();
        let _ = peer.request_keyframe(track.metadata.ssrc).await;
        let _ = proxy.send_event(ViewerEvent::Wake);

        // Return the previous capture slot to the host after the switch succeeds.
        if let Some(id) = retire_screen.take()
            && let Err(error) = sc.set_screen_capture(id, false).await
        {
            tracing::warn!(%error, id, "failed to retire previous screen capture");
        }
        let next = loop {
            tokio::select! {
                result = &mut worker.finished => {
                    result.context("视频解码线程异常退出")??;
                    bail!("远端视频轨道已关闭");
                }
                command = commands.recv() => {
                    let screen_id = match command {
                        None => return Ok(()),
                        Some(ViewerCommand::SwitchScreen(id)) => id,
                        Some(ViewerCommand::OpenPopout { screen, window, state, ready }) => {
                            let result = async {
                                let source = capture_screen(&sc, peer, screen).await?;
                                lock_state(&state).track_index = source.index;
                                let worker = spawn_decode_worker(&source, state, proxy.clone(), ViewerEvent::Popout(window)).await?;
                                source.start();
                                let _ = peer.request_keyframe(source.metadata.ssrc).await;
                                popouts.insert(screen, source);
                                Ok(worker)
                            }.await;
                            let _ = ready.send(result);
                            let _ = proxy.send_event(ViewerEvent::Popout(window));
                            continue;
                        }
                        Some(ViewerCommand::ClosePopout(screen)) => {
                            let source = popouts.remove(&screen);
                            if sc.mouse_screen(track.index).is_some_and(|(id, _, _)| id == screen)
                                || source.as_ref().is_some_and(|s| Arc::ptr_eq(s, &track))
                            {
                                continue;
                            }
                            if let Some(source) = source {
                                source.pause();
                            }
                            if let Err(error) = sc.set_screen_capture(screen, false).await {
                                tracing::warn!(%error, screen, "failed to retire popout capture");
                            }
                            continue;
                        }
                    };
                    match capture_screen(&sc, peer, screen_id).await {
                        Ok(next) => break next,
                        Err(error) => {
                            lock_state(state).hud_notice = Some((
                                format!("切换屏幕失败：{error:#}"), Instant::now() + Duration::from_secs(4),
                            ));
                            let _ = proxy.send_event(ViewerEvent::Wake);
                        }
                    }
                }
            }
        };
        if !Arc::ptr_eq(&track, &next) {
            let previous_screen = sc.mouse_screen(track.index);
            let shared = popouts.values().any(|source| Arc::ptr_eq(source, &track));
            if !shared {
                track.pause();
            }
            drop(worker);
            lock_state(state).latest = None;
            worker = spawn_decode_worker(&next, state.clone(), proxy.clone(), ViewerEvent::Wake).await?;
            track = next;
            retire_screen = previous_screen.filter(|_| !shared).map(|(id, _, _)| id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::publish::{EncodingSettings, format::Negotiated};
    use crate::media::encoding::{Backend, Codec};
    use crate::platform::macos::{capture, decoder, encoder, keymap::winit_keycode_to_hid};

    #[tokio::test]
    async fn held_command_releases_original_hid_even_in_a_local_drawer() {
        use crate::features::remote_input::{InputEvent, InputWork, KeyInput};
        let input = RemoteInput::default();
        input.set_keyboard_platform(farwing_protocol::Platform::Windows);
        input.set_ready(true);
        input.enable(MouseMode::Local, false).unwrap();
        input.confirm_neutral(input.activation_generation());
        let mut held = HashMap::new();
        let key = KeyCode::SuperRight;
        forward_key(&mut held, &input, INPUT_OWNER, key, ElementState::Pressed, true, true);
        forward_key(&mut held, &input, INPUT_OWNER, key, ElementState::Pressed, true, false);
        forward_key(
            &mut held,
            &input,
            INPUT_OWNER,
            KeyCode::KeyP,
            ElementState::Pressed,
            false,
            false,
        );
        assert_eq!(held.len(), 1);
        forward_key(&mut held, &input, INPUT_OWNER, key, ElementState::Released, false, false);
        assert!(held.is_empty());
        for (down, repeat) in [(true, false), (true, true), (false, false)] {
            let InputWork::Event(event) =
                tokio::time::timeout(Duration::from_secs(1), input.next())
                    .await
                    .unwrap()
            else {
                panic!("expected a key event");
            };
            let InputEvent::Key {
                key,
                down: actual_down,
            } = event.event
            else {
                panic!("expected keyboard input");
            };
            assert_eq!(actual_down, down);
            assert_eq!(
                key,
                KeyInput::Usage {
                    usage: 0x0007_00e4,
                    repeat
                }
            );
            input.complete(&event, Ok(()));
        }
    }

    #[test]
    fn selected_track_reports_decode_and_render_fps_to_the_host() {
        use crate::features::stream_control::wire::{self, SessionBody};
        use crate::protocol::peer::{self, FrameType, flags};

        let monitor = PerformanceMonitor::new("test");
        let track = monitor.for_video_track(2);
        monitor.set_active_video_track(2);
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let (sc, _messages, _echo) = StreamControlHandle::new(
            profile,
            monitor.clone(),
            crate::features::stream_control::ControlEndpoints::native(),
            crate::protocol::peer::hello(&[]),
        );
        sc.set_viewing_enabled(true);
        let hello =
            farwing_protocol::peer::Hello::new(env!("CARGO_PKG_VERSION"), Default::default());
        sc.handle_protocol_message(&peer::framed(FrameType::Hello, flags::RESPONSE, 1, &hello))
            .unwrap();

        let now = Instant::now();
        use farwing_net::rtc::receive::ReceiveStats as _;
        track.record_received_frame(Duration::ZERO, 90_000, now, true, None, Duration::ZERO);
        record_frame_timing(
            &track,
            now,
            (1280, 720),
            true,
            Duration::from_millis(4),
            FrameSenderTiming::default(),
        );
        // PerformanceMonitor samples rates over a one-second window.
        std::thread::sleep(Duration::from_millis(1010));
        let bytes = sc
            .receiver_stats_frame()
            .expect("selected track has a receive rate");
        let Some(SessionBody::ReceiverStats(stats)) = wire::decode(&bytes).unwrap().unwrap().body
        else {
            panic!("expected ReceiverStats");
        };
        assert!(stats.decode_fps > 0.0 && stats.render_fps > 0.0);
        assert_eq!(stats.decode_fps, stats.receive_fps);
        assert_eq!(stats.render_fps, stats.receive_fps);
        assert_eq!(stats.decode_delay_ms, 4.0);
        assert_eq!(monitor.snapshot().decoded_resolution, Some((1280, 720)));
    }

    #[test]
    fn reconnect_only_after_connection_and_within_retry_budget() {
        assert!(!should_auto_reconnect(false, None, 0));
        assert!(!should_auto_reconnect(false, Some("SESSION_SWITCH"), 1));
        for error in [
            None,
            Some("SESSION_SWITCH"),
            Some("ICE connection failed"),
            Some(""),
        ] {
            for attempt in 0..5 {
                assert!(should_auto_reconnect(true, error, attempt));
            }
            assert!(!should_auto_reconnect(true, error, 5));
            assert!(!should_auto_reconnect(true, error, u32::MAX));
        }
        for error in [
            "主机拒绝了连接",
            "密码错误",
            "请输入访问码",
            "Permission DENIED",
            "401 Unauthorized",
            "Rejected by host",
            "403 Forbidden",
            "The remote device declined the connection",
            "authentication failed",
        ] {
            assert!(!should_auto_reconnect(true, Some(error), 0), "{error}");
        }
    }

    #[test]
    fn remote_cursor_uses_windows_system_ids_and_safe_fallbacks() {
        for (id, expected) in [
            (32512, CursorIcon::Default),
            (32513, CursorIcon::Text),
            (32514, CursorIcon::Wait),
            (32515, CursorIcon::Crosshair),
            (32642, CursorIcon::NwseResize),
            (32643, CursorIcon::NeswResize),
            (32644, CursorIcon::EwResize),
            (32645, CursorIcon::NsResize),
            (32646, CursorIcon::Move),
            (32648, CursorIcon::NotAllowed),
            (32649, CursorIcon::Pointer),
            (32650, CursorIcon::Progress),
            (32651, CursorIcon::Help),
            (-1, CursorIcon::Default),
            (0, CursorIcon::Default),
        ] {
            assert_eq!(map_remote_cursor_icon(id), expected, "IDC {id}");
        }
    }

    #[test]
    fn audio_diagnostics_distinguish_startup_missing_stream_and_playback() {
        use crate::media::audio::AudioSnapshot;
        use viewer_panels::audio_diagnostic_status;
        let mut audio = AudioSnapshot::default();
        assert_eq!(audio_diagnostic_status(&audio, false), "等待远端音频流…");
        assert_eq!(
            audio_diagnostic_status(&audio, true),
            "未收到远端音频流（远端无播放声卡或未开启音频输出）"
        );
        audio.receiving = true;
        audio.device = "MacBook Pro".into();
        for streaming in [false, true] {
            assert_eq!(
                audio_diagnostic_status(&audio, streaming),
                "正在播放 · MacBook Pro"
            );
        }
    }

    #[test]
    fn local_text_drawers_block_keyboard_forwarding() {
        assert!(ViewerDrawer::Unlock.accepts_text());
        assert!(ViewerDrawer::Display.accepts_text());
        assert!(ViewerDrawer::Files.accepts_text());
        assert!(ViewerDrawer::Ports.accepts_text());
        assert!(!ViewerDrawer::Clipboard.accepts_text());
        assert!(!ViewerDrawer::Annotation.accepts_text());
        assert!(!ViewerDrawer::Audio.accepts_text());
        assert!(!ViewerDrawer::None.accepts_text());
    }

    #[test]
    fn video_and_metal_coordinates_clear_the_full_drawer_inset() {
        use crate::platform::macos::metal_view::compute_video_rect;
        for (w, h, inset) in [(2560, 1520, 552.0), (900, 1440, 340.0), (1280, 720, 216.0)] {
            let (norm, ndc) = compute_video_rect(w, h, 1920, 1080, inset);
            let width = w as f32;
            let height = h as f32;
            assert!(norm[1] * height >= inset - 0.001);
            assert!(ndc[3] <= 1.0 - 2.0 * inset / height + 1e-6);
            let video_width = (norm[2] - norm[0]) * width;
            let video_height = (norm[3] - norm[1]) * height;
            assert!((video_width / video_height - 16.0 / 9.0).abs() < 1e-5);
            assert!(((norm[1] + norm[3]) * height - height - inset).abs() < 0.001);
        }
    }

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
            crate::media::selection::resolve_gpu,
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

    #[tokio::test]
    async fn default_device_preferences_enable_clipboard_and_persist_toggles() {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let new_handle = || {
            let (handle, _ctrl, _echo) = StreamControlHandle::new(
                profile,
                PerformanceMonitor::new("auto"),
                crate::features::stream_control::ControlEndpoints::native(),
                crate::protocol::peer::hello(&[
                    crate::protocol::peer::feature::CLIPBOARD,
                    crate::protocol::peer::feature::CLIPBOARD_FILES,
                ]),
            );
            handle
        };

        let alphabet = b"abcdefghijklmnopqrstuvwxyz234567";
        let host_id: String = uuid::Uuid::new_v4()
            .as_bytes()
            .iter()
            .map(|b| alphabet[(b & 0x1f) as usize] as char)
            .collect();
        let store = ViewingSettingsStore::new("test-macos-clipboard", &host_id).unwrap();

        // First connection: no saved file -> defaults enable clipboard sync and file clipboard.
        let mut prefs = stream_control::saved_preferences(stream_control::default_settings(profile));
        prefs.device = Some(store.load_device().await.unwrap());
        let first = new_handle();
        first.restore_preferences(prefs).unwrap();
        let snap = first.clipboard().snapshot();
        assert!(snap.enabled, "clipboard sync must default to enabled on macOS");
        assert!(snap.files, "file clipboard must default to enabled on macOS");

        // User toggles both off -> persisted by local_preference_writer and restored on next session.
        let mut writer = store.clone().bind_local_preferences(first.clone());
        first.set_clipboard_enabled(false).unwrap();
        first.set_clipboard_files(false);
        writer.finish().await;

        let mut next_prefs =
            stream_control::saved_preferences(stream_control::default_settings(profile));
        next_prefs.device = Some(store.load_device().await.unwrap());
        let second = new_handle();
        second.restore_preferences(next_prefs).unwrap();
        let snap2 = second.clipboard().snapshot();
        assert!(!snap2.enabled, "saved clipboard_sync=false must be restored");
        assert!(!snap2.files, "saved clipboard_files=false must be restored");

        // Clean up the temporary test preference file.
        if let Ok(path) = crate::storage::path(format!(
            "viewing/{:x}/{host_id}.json",
            <sha2::Sha256 as sha2::Digest>::digest(b"test-macos-clipboard")
        )) {
            let _ = std::fs::remove_file(path);
        }
    }

    #[tokio::test]
    async fn saved_stream_display_and_input_preferences_roundtrip() {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let alphabet = b"abcdefghijklmnopqrstuvwxyz234567";
        let host_id: String = uuid::Uuid::new_v4()
            .as_bytes()
            .iter()
            .map(|b| alphabet[(b & 0x1f) as usize] as char)
            .collect();
        let store = ViewingSettingsStore::new("test-macos-session-prefs", &host_id).unwrap();

        // 1. Resolution + DPI persistence, partial clear ("恢复初始"), full clear.
        store.save_display_resolution_sync(0, Some((1280, 1024))).unwrap();
        store.save_display_dpi_sync(0, Some(125)).unwrap();
        let displays = store.load_displays().await.unwrap();
        assert_eq!(
            displays.get(&0).copied(),
            Some(SavedDisplay {
                width: Some(1280),
                height: Some(1024),
                dpi: Some(125),
            })
        );
        store.save_display_resolution_sync(0, None).unwrap();
        let displays = store.load_displays().await.unwrap();
        assert_eq!(
            displays.get(&0).copied(),
            Some(SavedDisplay {
                width: None,
                height: None,
                dpi: Some(125),
            })
        );
        store.save_display_dpi_sync(0, None).unwrap();
        assert!(store.load_displays().await.unwrap().is_empty());

        // 2. Per-host input overrides persistence.
        let overrides = SavedInputOverrides {
            swap_cmd_ctrl: Some(false),
            invert_scroll: Some(true),
        };
        store.save_input_overrides_sync(overrides).unwrap();
        assert_eq!(store.load_input_overrides().await.unwrap(), Some(overrides));

        // 3. Stream settings + display + input overrides coexist without clobbering each other.
        store.save_display_resolution_sync(0, Some((1280, 1024))).unwrap();
        let mut custom = stream_control::default_settings(profile);
        custom.quality = StreamQuality::Custom;
        custom.custom_bitrate_mbps = 28;
        custom.frame_rate = crate::media::FrameRateChoice::Fps60;
        store.save(custom).await.unwrap();

        let reloaded_stream = store.load().await.unwrap().expect("saved stream settings");
        assert_eq!(reloaded_stream.quality, StreamQuality::Custom);
        assert_eq!(reloaded_stream.custom_bitrate_mbps, 28);
        assert_eq!(reloaded_stream.frame_rate, crate::media::FrameRateChoice::Fps60);
        assert_eq!(
            store.load_displays().await.unwrap().get(&0).copied(),
            Some(SavedDisplay {
                width: Some(1280),
                height: Some(1024),
                dpi: None,
            })
        );
        assert_eq!(store.load_input_overrides().await.unwrap(), Some(overrides));

        // Clean up the temporary test preference file.
        if let Ok(path) = crate::storage::path(format!(
            "viewing/{:x}/{host_id}.json",
            <sha2::Sha256 as sha2::Digest>::digest(b"test-macos-session-prefs")
        )) {
            let _ = std::fs::remove_file(path);
        }
    }

    #[tokio::test]
    async fn transport_recovery_restores_control_and_accepts_clicks_when_focused() {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let (sc, _ctrl, _echo) = StreamControlHandle::new(
            profile,
            PerformanceMonitor::new("auto"),
            crate::features::stream_control::ControlEndpoints::native(),
            crate::protocol::peer::hello(&[]),
        );
        sc.set_viewing_enabled(true);
        sc.mouse().set_ready(true);
        sc.mouse().set_host_input_allowed(true);

        // Simulate active mouse control before a relay send timeout interrupts transport.
        sc.mouse().enable(MouseMode::Local, false).unwrap();
        let mut win_input = WindowInput::new(INPUT_OWNER);
        win_input.focused = true;
        win_input.confirm_neutral(sc.mouse());
        assert_eq!(sc.mouse().mode(), MouseMode::Local);
        assert!(!sc.mouse().waiting_for_neutral());

        // Trigger transport recovery: control mode MUST stay Local (never dropped
        // to View-only) and never require manual reactivation or neutral lock.
        sc.mouse().pause_for_recovery("simulated relay timeout");
        assert_eq!(sc.mouse().mode(), MouseMode::Local);
        assert!(sc.mouse().transport_recovering());
        assert!(!sc.mouse().waiting_for_neutral());

        // Drain the recovery pass -> emits releases + empty authoritative snapshot.
        let work = sc.mouse().next().await;
        let epoch = match work {
            crate::features::remote_input::InputWork::Recovery(rec) => {
                assert!(rec.snapshot.keys.is_empty());
                assert_eq!(rec.snapshot.buttons, 0);
                rec.epoch
            }
            _ => panic!("expected InputWork::Recovery after pause_for_recovery"),
        };
        sc.mouse().finish_transport_recovery(epoch, Ok(()));
        assert_eq!(sc.mouse().mode(), MouseMode::Local);
        assert!(!sc.mouse().transport_recovering());
        assert!(!sc.mouse().waiting_for_neutral());

        // Mouse clicks must be accepted immediately without any View->Local toggle.
        sc.mouse().button(INPUT_OWNER, BUTTONS[0], true);
        let click = sc.mouse().next().await;
        assert!(matches!(
            click,
            crate::features::remote_input::InputWork::Event(ev)
                if matches!(ev.event, crate::features::remote_input::InputEvent::Button { down: true, .. })
        ));
    }
}
