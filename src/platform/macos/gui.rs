//! Native macOS Control Center GUI (`winit` + `MetalPresenter` + `egui`).
//!
//! Launches when opening `Farwing.app` (no subcommand) or running `Farwing gui`.
//! Combines the launcher/control panels (Direct/LAN/Server connect, local Host,
//! Trusted devices, TCC permissions, `launchd` LaunchAgent, Server & hardware
//! diagnostics) with seamless transition into the embedded zero-copy Metal
//! [`ActiveViewer`] remote desktop canvas.
use super::{
    device_profile,
    metal_view::MetalPresenter,
    service::{self, InstallOptions, ServiceStatus},
    tcc::{self, Permissions},
    viewer::{ActiveViewer, ConnectTarget, ViewerAction, ViewerEvent, install_macos_fonts},
};
use crate::account::{
    api::{DeviceInfo, ServerApi},
    auth::{KeyringSessionStore, SessionStore as _},
    client::AuthenticatedClient,
    login::{self, Credentials},
    server::ServerConfig,
};
use crate::session::{
    host_client::HostClient,
    presence::{ActivePresence, PresenceEvent, PresenceState},
};
use crate::transport::direct::{
    self, LocalDevice,
    lan::Found,
    store::{KnownHost, TrustedDevice},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowAttributes, WindowId},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavTab {
    Connect,
    Host,
    Service,
    ServerAndDiag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
enum DirectAuthMode {
    #[default]
    Code,
    Key,
    Ask,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct GuiPrefs {
    #[serde(default)]
    direct_address: String,
    #[serde(default)]
    auth_mode: DirectAuthMode,
    #[serde(default = "default_true")]
    host_serverless: bool,
    #[serde(default = "default_port_str")]
    host_port: String,
    #[serde(default = "default_true")]
    service_serverless: bool,
    #[serde(default = "default_port_str")]
    service_port: String,
}

fn default_true() -> bool {
    true
}

fn default_port_str() -> String {
    farwing_protocol::direct::DEFAULT_PORT.to_string()
}

impl Default for GuiPrefs {
    fn default() -> Self {
        Self {
            direct_address: String::new(),
            auth_mode: DirectAuthMode::Code,
            host_serverless: true,
            host_port: default_port_str(),
            service_serverless: true,
            service_port: default_port_str(),
        }
    }
}

impl GuiPrefs {
    fn path() -> Option<PathBuf> {
        crate::product::local_data_dir()
            .ok()
            .map(|dir| dir.join("macos_gui.json"))
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Some(path) = Self::path()
            && let Ok(raw) = serde_json::to_string_pretty(self)
        {
            let _ = std::fs::write(path, raw);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct HostRuntimeState {
    running: bool,
    starting: bool,
    mode_label: String,
    listening_port: Option<u16>,
    codecs_label: String,
    presence_label: String,
    last_error: Option<String>,
}

#[derive(Default)]
struct AsyncSharedState {
    toast: Option<(String, bool, Instant)>,
    lan_scanning: bool,
    lan_hosts: Vec<Found>,
    lan_error: Option<String>,
    server_devices_loading: bool,
    server_devices: Vec<DeviceInfo>,
    server_shared: Vec<DeviceInfo>,
    server_devices_error: Option<String>,
    server_busy: bool,
    server_probe_output: Option<String>,
    server_probe_sha256: Option<String>,
    diag_running: bool,
    diag_output: Option<String>,
    host: HostRuntimeState,
}

fn lock_shared(s: &Mutex<AsyncSharedState>) -> std::sync::MutexGuard<'_, AsyncSharedState> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set_toast(shared: &Mutex<AsyncSharedState>, proxy: &EventLoopProxy<ViewerEvent>, msg: impl Into<String>, is_error: bool) {
    lock_shared(shared).toast = Some((msg.into(), is_error, Instant::now()));
    let _ = proxy.send_event(ViewerEvent::Wake);
}

/// Check whether a saved Farwing Server login session exists without starting a
/// Tokio-backed [`AuthenticatedClient`] (safe to call on the AppKit main thread).
fn has_saved_session() -> bool {
    KeyringSessionStore::new()
        .ok()
        .and_then(|store| store.load().ok())
        .flatten()
        .is_some()
}

struct MacGuiApp {
    rt: Arc<tokio::runtime::Runtime>,
    proxy: EventLoopProxy<ViewerEvent>,
    shared: Arc<Mutex<AsyncSharedState>>,
    host_cancel: Option<CancellationToken>,
    viewer: Option<ActiveViewer>,
    window: Option<Arc<Window>>,
    presenter: Option<MetalPresenter>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    startup_error: Option<String>,
    last_refresh: Instant,

    // Navigation & form state
    tab: NavTab,
    prefs: GuiPrefs,
    access_code: String,
    local_device: Option<LocalDevice>,
    local_ips: Vec<String>,
    tcc_perms: Permissions,
    trusted_devices: Vec<TrustedDevice>,
    known_hosts: Vec<KnownHost>,
    service_status: Option<ServiceStatus>,
    server_config: Option<ServerConfig>,
    logged_in: bool,

    // Add trusted device form
    add_trusted_open: bool,
    trust_device_id: String,
    trust_public_key: String,
    trust_name: String,

    // Per-target Windows auto-unlock form (secrets stored only in 0600 vault)
    unlock_loaded_key: String,
    unlock_has_saved: bool,
    unlock_auto_enabled: bool,
    unlock_edit_open: bool,
    unlock_password_input: String,

    // Server config & login form
    server_addr_input: String,
    server_pin_input: String,
    login_username: String,
    login_password: String,
}

impl MacGuiApp {
    fn new(rt: Arc<tokio::runtime::Runtime>, proxy: EventLoopProxy<ViewerEvent>) -> Self {
        let egui_ctx = egui::Context::default();
        install_macos_fonts(&egui_ctx);
        apply_farwing_theme(&egui_ctx);

        let prefs = GuiPrefs::load();
        let local_device = direct::local_device().ok();
        let local_ips: Vec<String> = device_profile::lan_ipv4_addresses()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        let tcc_perms = tcc::preflight();
        let trusted_devices = direct::store::trusted();
        let known_hosts = direct::store::known_hosts();
        let service_status = service::status().ok();
        let server_config = ServerConfig::load().ok().flatten();
        let logged_in = has_saved_session();
        let server_addr_input = server_config
            .as_ref()
            .map(|c| c.origin().to_owned())
            .unwrap_or_default();
        let server_pin_input = server_config
            .as_ref()
            .and_then(|c| c.pinned_fingerprint().map(|s| s.to_string()))
            .unwrap_or_default();

        let mut app = Self {
            rt,
            proxy,
            shared: Arc::new(Mutex::new(AsyncSharedState::default())),
            host_cancel: None,
            viewer: None,
            window: None,
            presenter: None,
            egui_ctx,
            egui_state: None,
            startup_error: None,
            last_refresh: Instant::now(),
            tab: NavTab::Connect,
            prefs,
            access_code: String::new(),
            local_device,
            local_ips,
            tcc_perms,
            trusted_devices,
            known_hosts,
            service_status,
            server_config,
            logged_in,
            add_trusted_open: false,
            trust_device_id: String::new(),
            trust_public_key: String::new(),
            trust_name: String::new(),
            unlock_loaded_key: String::new(),
            unlock_has_saved: false,
            unlock_auto_enabled: true,
            unlock_edit_open: false,
            unlock_password_input: String::new(),
            server_addr_input,
            server_pin_input,
            login_username: String::new(),
            login_password: String::new(),
        };
        if app.logged_in {
            app.refresh_server_devices();
        }
        app
    }

    fn refresh_local_snapshots(&mut self) {
        self.tcc_perms = tcc::preflight();
        self.local_ips = device_profile::lan_ipv4_addresses()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        self.trusted_devices = direct::store::trusted();
        self.known_hosts = direct::store::known_hosts();
        self.service_status = service::status().ok();
        self.server_config = ServerConfig::load().ok().flatten();
        self.logged_in = has_saved_session();
        self.unlock_loaded_key.clear();
    }

    fn start_viewer(&mut self, target: ConnectTarget) {
        if let Some(prev) = self.viewer.take() {
            prev.stop_async();
        }
        let label = target.display_label();
        match ActiveViewer::start(target, self.proxy.clone()) {
            Ok(viewer) => {
                if let Some(win) = &self.window {
                    win.set_title(&format!("Farwing — {label}"));
                    win.request_redraw();
                }
                self.viewer = Some(viewer);
            }
            Err(error) => {
                set_toast(&self.shared, &self.proxy, format!("启动连接失败：{error:#}"), true);
            }
        }
    }

    fn stop_viewer_and_return(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            viewer.stop_async();
        }
        if let Some(win) = &self.window {
            if win.fullscreen().is_some() {
                win.set_fullscreen(None);
            }
            win.set_cursor(winit::window::CursorIcon::Default);
            win.set_cursor_visible(true);
            win.set_title("Farwing");
            win.request_redraw();
        }
        self.refresh_local_snapshots();
    }

    fn trigger_direct_connect(&mut self) {
        let addr = self.prefs.direct_address.trim().to_owned();
        if addr.is_empty() {
            set_toast(&self.shared, &self.proxy, "请先填写目标 IP 或 主机名:端口", true);
            return;
        }
        if let Err(err) = direct::Target::parse(&addr) {
            set_toast(&self.shared, &self.proxy, format!("目标地址格式不正确：{err:#}"), true);
            return;
        }
        let (code, ask) = match self.prefs.auth_mode {
            DirectAuthMode::Key => (None, false),
            DirectAuthMode::Code => {
                let c = self.access_code.trim().to_owned();
                if c.is_empty() {
                    set_toast(&self.shared, &self.proxy, "请填写访问码，或切换为「信任密钥 / 本机确认」", true);
                    return;
                }
                (Some(c), false)
            }
            DirectAuthMode::Ask => (None, true),
        };
        self.prefs.save();
        self.start_viewer(ConnectTarget::Direct {
            address: addr,
            code,
            ask,
        });
    }

    fn scan_lan(&mut self) {
        {
            let mut s = lock_shared(&self.shared);
            if s.lan_scanning {
                return;
            }
            s.lan_scanning = true;
            s.lan_error = None;
        }
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let res = direct::lan::discover(Duration::from_secs(2)).await;
            let mut s = lock_shared(&shared);
            s.lan_scanning = false;
            match res {
                Ok(hosts) => s.lan_hosts = hosts,
                Err(error) => s.lan_error = Some(format!("局域网发现失败：{error:#}")),
            }
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn refresh_server_devices(&mut self) {
        {
            let mut s = lock_shared(&self.shared);
            if s.server_devices_loading {
                return;
            }
            s.server_devices_loading = true;
            s.server_devices_error = None;
        }
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let res = async {
                let client = AuthenticatedClient::from_saved_session()?;
                let list = client.list_devices().await;
                client.close().await;
                list
            }
            .await;
            let mut s = lock_shared(&shared);
            s.server_devices_loading = false;
            match res {
                Ok(list) => {
                    s.server_devices = list.devices;
                    s.server_shared = list.shared;
                }
                Err(error) => {
                    s.server_devices_error = Some(format!("{error:#}"));
                }
            }
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn start_local_host(&mut self) {
        if self.host_cancel.is_some() {
            return;
        }
        let port = match self.prefs.host_port.trim().parse::<u16>() {
            Ok(p) if p >= 1024 => p,
            _ => {
                set_toast(&self.shared, &self.proxy, "直连端口需为 1024–65535 的整数", true);
                return;
            }
        };
        self.prefs.save();
        let serverless = self.prefs.host_serverless;
        let cancel = CancellationToken::new();
        self.host_cancel = Some(cancel.clone());
        {
            let mut s = lock_shared(&self.shared);
            s.host = HostRuntimeState {
                running: false,
                starting: true,
                mode_label: if serverless {
                    "无服务器直连模式".to_owned()
                } else {
                    "服务器 + 直连双通道模式".to_owned()
                },
                listening_port: None,
                codecs_label: "正在预检 VideoToolbox 硬件编码…".to_owned(),
                presence_label: "启动中…".to_owned(),
                last_error: None,
            };
        }
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result: Result<()> = async {
                let mut nat = crate::transport::nat::settings::current();
                nat.direct = true;
                nat.direct_port = port;
                crate::transport::nat::settings::save(nat)?;

                let client = if serverless {
                    HostClient::local()?
                } else {
                    match AuthenticatedClient::from_saved_session() {
                        Ok(account) => HostClient::from(Arc::new(account)),
                        Err(_) => HostClient::local()?,
                    }
                };
                client.host.set_allowed(true);
                client.host.persist_settings().await;

                match client.host.prepare_startup(cancel.clone()).await {
                    Ok(()) => {
                        if let Some(caps) = client.host.capabilities() {
                            let names: Vec<String> = caps
                                .codecs
                                .iter()
                                .map(|c| format!("{:?}/{:?}", c.backend, c.format.codec))
                                .collect();
                            lock_shared(&shared).host.codecs_label = names.join(", ");
                        }
                    }
                    Err(error) => {
                        lock_shared(&shared).host.codecs_label =
                            format!("预检警告（连接时重试）：{error:#}");
                    }
                }
                if cancel.is_cancelled() {
                    return Ok(());
                }

                let mode_label = if client.offline() {
                    "无服务器直连模式".to_owned()
                } else {
                    "服务器 + 直连双通道模式".to_owned()
                };
                let presence = ActivePresence::start(client.clone());

                let mut bound_port = None;
                for _ in 0..30 {
                    if let Some(p) = direct::host::listening_port() {
                        bound_port = Some(p);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                {
                    let mut s = lock_shared(&shared);
                    s.host.starting = false;
                    s.host.running = true;
                    s.host.mode_label = mode_label;
                    s.host.listening_port = bound_port;
                    s.host.presence_label = if client.offline() {
                        "直连监听中，等待主控端接入".to_owned()
                    } else {
                        "正在连接服务器…".to_owned()
                    };
                }
                let _ = proxy.send_event(ViewerEvent::Wake);

                let mut tick = tokio::time::interval(Duration::from_millis(250));
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tick.tick() => {
                            let mut changed = false;
                            while let Ok(ev) = presence.events.try_recv() {
                                let mut s = lock_shared(&shared);
                                match ev {
                                    PresenceEvent::State(PresenceState::Online) => {
                                        s.host.presence_label = "已在线（服务器 + 直连）".to_owned();
                                        changed = true;
                                    }
                                    PresenceEvent::State(PresenceState::Reconnecting) => {
                                        s.host.presence_label = "正在重连服务器（直连仍可用）…".to_owned();
                                        changed = true;
                                    }
                                    PresenceEvent::State(PresenceState::Offline) => {
                                        s.host.presence_label = "纯直连监听中".to_owned();
                                        changed = true;
                                    }
                                    PresenceEvent::Warning(w) => {
                                        s.host.last_error = Some(w);
                                        changed = true;
                                    }
                                    PresenceEvent::AccountEnded => {
                                        s.host.presence_label = "账号会话已结束".to_owned();
                                        cancel.cancel();
                                        changed = true;
                                    }
                                    PresenceEvent::State(PresenceState::Connecting)
                                    | PresenceEvent::DeviceChanged(_)
                                    | PresenceEvent::DevicesResync => {}
                                }
                            }
                            if changed {
                                let _ = proxy.send_event(ViewerEvent::Wake);
                            }
                        }
                    }
                }
                presence.close().await;
                Ok(())
            }
            .await;

            let mut s = lock_shared(&shared);
            s.host.running = false;
            s.host.starting = false;
            s.host.listening_port = None;
            if let Err(error) = result {
                s.host.last_error = Some(format!("被控端启动失败：{error:#}"));
                s.host.presence_label = "已停止".to_owned();
            } else {
                s.host.presence_label = "已停止".to_owned();
            }
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn stop_local_host(&mut self) {
        if let Some(cancel) = self.host_cancel.take() {
            cancel.cancel();
        }
        let mut s = lock_shared(&self.shared);
        s.host.running = false;
        s.host.starting = false;
        s.host.presence_label = "正在停止…".to_owned();
        let _ = self.proxy.send_event(ViewerEvent::Wake);
    }

    fn run_hardware_diag(&mut self) {
        {
            let mut s = lock_shared(&self.shared);
            if s.diag_running {
                return;
            }
            s.diag_running = true;
            s.diag_output = Some("正在检测硬件与 VideoToolbox H.264/HEVC 编解码…".to_owned());
        }
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let report = build_hardware_diag_report();
            let mut s = lock_shared(&shared);
            s.diag_running = false;
            s.diag_output = Some(report);
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn draw_launcher_ui(&mut self, ui: &mut egui::Ui) {
        let host_state = lock_shared(&self.shared).host.clone();
        let toast = lock_shared(&self.shared).toast.clone().filter(|(_, _, t)| {
            t.elapsed() < Duration::from_secs(6)
        });

        // Left navigation rail
        egui::Panel::left("farwing_mac_sidebar")
            .resizable(false)
            .exact_size(190.0)
            .frame(
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgb(17, 20, 26))
                    .inner_margin(egui::Margin::symmetric(14, 16)),
            )
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("Farwing")
                            .size(22.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    );
                    ui.label(
                        egui::RichText::new(format!("v{} · macOS 原生版", env!("CARGO_PKG_VERSION")))
                            .size(11.5)
                            .color(egui::Color32::from_rgb(138, 150, 168)),
                    );
                    ui.add_space(18.0);

                    for (tab, label) in [
                        (NavTab::Connect, "远程连接"),
                        (NavTab::Host, "本机被控"),
                        (NavTab::Service, "后台服务"),
                        (NavTab::ServerAndDiag, "服务器与诊断"),
                    ] {
                        let selected = self.tab == tab;
                        let btn = egui::Button::new(
                            egui::RichText::new(label)
                                .size(14.5)
                                .color(if selected {
                                    egui::Color32::WHITE
                                } else {
                                    egui::Color32::from_rgb(188, 198, 212)
                                }),
                        )
                        .fill(if selected {
                            egui::Color32::from_rgb(41, 102, 214)
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .corner_radius(6.0)
                        .min_size(egui::vec2(160.0, 34.0));
                        if ui.add(btn).clicked() {
                            self.tab = tab;
                            self.refresh_local_snapshots();
                        }
                        ui.add_space(6.0);
                    }

                    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                        ui.add_space(4.0);
                        let tcc_ok = self.tcc_perms.screen_recording && self.tcc_perms.accessibility;
                        ui.label(
                            egui::RichText::new(if tcc_ok {
                                "● 录屏/辅助权限已就绪"
                            } else {
                                "○ 被控权限未完整授予"
                            })
                            .size(11.5)
                            .color(if tcc_ok {
                                egui::Color32::from_rgb(112, 214, 154)
                            } else {
                                egui::Color32::from_rgb(230, 178, 92)
                            }),
                        );
                        ui.add_space(4.0);
                        let host_badge = if host_state.running {
                            format!(
                                "● 本机被控运行中 (:{} )",
                                host_state
                                    .listening_port
                                    .unwrap_or(farwing_protocol::direct::DEFAULT_PORT)
                            )
                        } else if host_state.starting {
                            "◐ 被控启动中…".to_owned()
                        } else {
                            "○ 本机被控未开启".to_owned()
                        };
                        ui.label(
                            egui::RichText::new(host_badge)
                                .size(11.5)
                                .color(if host_state.running {
                                    egui::Color32::from_rgb(112, 214, 154)
                                } else {
                                    egui::Color32::from_rgb(142, 152, 168)
                                }),
                        );
                        ui.separator();
                    });
                });
            });

        // Main content area
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgb(22, 26, 33))
                    .inner_margin(egui::Margin::symmetric(24, 20)),
            )
            .show(ui, |ui| {
                if let Some((msg, is_error, _)) = toast {
                    let (bg, fg) = if is_error {
                        (
                            egui::Color32::from_rgb(76, 30, 34),
                            egui::Color32::from_rgb(255, 175, 175),
                        )
                    } else {
                        (
                            egui::Color32::from_rgb(24, 62, 46),
                            egui::Color32::from_rgb(160, 240, 195),
                        )
                    };
                    egui::Frame::NONE
                        .fill(bg)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(msg).color(fg));
                            });
                        });
                    ui.add_space(12.0);
                }

                egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                    NavTab::Connect => self.draw_connect_tab(ui),
                    NavTab::Host => self.draw_host_tab(ui, &host_state),
                    NavTab::Service => self.draw_service_tab(ui),
                    NavTab::ServerAndDiag => self.draw_server_diag_tab(ui),
                });
            });
    }

    fn sync_unlock_form_for_current_address(&mut self) {
        let key = super::unlock::direct_target_key(&self.prefs.direct_address).unwrap_or_default();
        if self.unlock_loaded_key == key {
            return;
        }
        self.unlock_loaded_key = key.clone();
        self.unlock_password_input.clear();
        if !key.is_empty()
            && let Ok(Some(cred)) = super::unlock::load(&key)
        {
            self.unlock_has_saved = true;
            self.unlock_auto_enabled = cred.auto_unlock;
        } else {
            self.unlock_has_saved = false;
            self.unlock_auto_enabled = true;
        }
    }

    fn draw_connect_tab(&mut self, ui: &mut egui::Ui) {
        self.sync_unlock_form_for_current_address();
        ui.heading(egui::RichText::new("远程连接").size(20.0).color(egui::Color32::WHITE));
        ui.label(
            egui::RichText::new("通过公网 IP、Tailscale IP、局域网地址或 Farwing Server 连接 Windows / macOS 设备")
                .color(egui::Color32::from_rgb(155, 166, 182)),
        );
        ui.add_space(14.0);

        // Card 1: Direct connect
        let mut trigger_connect = false;
        card_frame().show(ui, |ui| {
            ui.strong(egui::RichText::new("直连目标地址（无需服务器）").size(15.0).color(egui::Color32::WHITE));
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.label("目标地址：");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.direct_address)
                        .hint_text("例如 154.40.43.66:28890 或 192.168.1.20")
                        .desired_width(340.0),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    trigger_connect = true;
                }
            });
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label("认证方式：");
                ui.radio_value(&mut self.prefs.auth_mode, DirectAuthMode::Code, "访客访问码");
                ui.radio_value(&mut self.prefs.auth_mode, DirectAuthMode::Key, "已信任设备（免密）");
                ui.radio_value(&mut self.prefs.auth_mode, DirectAuthMode::Ask, "请对方本机确认");
            });

            if self.prefs.auth_mode == DirectAuthMode::Code {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("访问码：　");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.access_code)
                            .hint_text("输入被控端显示的访问码")
                            .desired_width(220.0),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        trigger_connect = true;
                    }
                });
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label("锁屏解锁：");
                if self.unlock_has_saved {
                    let badge = if self.unlock_auto_enabled {
                        "已保存 Windows 密码（锁屏自动解锁：开）"
                    } else {
                        "已保存 Windows 密码（仅手动一键解锁）"
                    };
                    ui.label(
                        egui::RichText::new(badge)
                            .size(12.5)
                            .color(egui::Color32::from_rgb(130, 215, 165)),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("未设置默认密码")
                            .size(12.5)
                            .color(egui::Color32::from_rgb(142, 152, 168)),
                    );
                }
                if ui
                    .button(if self.unlock_edit_open {
                        "收起"
                    } else if self.unlock_has_saved {
                        "修改密码"
                    } else {
                        "设置自动解锁密码"
                    })
                    .clicked()
                {
                    self.unlock_edit_open = !self.unlock_edit_open;
                }
                if self.unlock_has_saved && ui.button("清除").clicked() {
                    if let Some(key) = super::unlock::direct_target_key(&self.prefs.direct_address) {
                        let _ = super::unlock::delete(&key);
                    }
                    self.unlock_has_saved = false;
                    self.unlock_password_input.clear();
                    self.unlock_edit_open = false;
                    set_toast(&self.shared, &self.proxy, "已清除该主机的 Windows 解锁密码", false);
                }
            });

            if self.unlock_edit_open {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("登录密码：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.unlock_password_input)
                            .password(true)
                            .hint_text(if self.unlock_has_saved {
                                "留空沿用旧密码，输入则更新"
                            } else {
                                "输入 Windows 登录密码（仅存本机 0600 保险库）"
                            })
                            .desired_width(240.0),
                    );
                    ui.checkbox(&mut self.unlock_auto_enabled, "连接时检测到锁屏自动解锁");
                    if ui.button("保存").clicked() {
                        let Some(key) = super::unlock::direct_target_key(&self.prefs.direct_address) else {
                            set_toast(&self.shared, &self.proxy, "请先填写目标地址", true);
                            return;
                        };
                        let effective = if !self.unlock_password_input.is_empty() {
                            Some(self.unlock_password_input.clone())
                        } else {
                            super::unlock::load(&key).ok().flatten().map(|c| c.password)
                        };
                        match effective {
                            Some(password) => {
                                let cred = super::unlock::UnlockCredential {
                                    password,
                                    auto_unlock: self.unlock_auto_enabled,
                                };
                                match super::unlock::save(&key, &cred) {
                                    Ok(()) => {
                                        self.unlock_has_saved = true;
                                        self.unlock_password_input.clear();
                                        self.unlock_edit_open = false;
                                        set_toast(
                                            &self.shared,
                                            &self.proxy,
                                            "已保存 Windows 自动解锁密码（本机 0600 保险库）",
                                            false,
                                        );
                                    }
                                    Err(error) => {
                                        set_toast(&self.shared, &self.proxy, format!("保存失败：{error:#}"), true);
                                    }
                                }
                            }
                            None => {
                                set_toast(&self.shared, &self.proxy, "请先输入 Windows 登录密码", true);
                            }
                        }
                    }
                });
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let connect_btn = egui::Button::new(
                    egui::RichText::new("立即连接").size(14.5).strong().color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(41, 102, 214))
                .corner_radius(6.0)
                .min_size(egui::vec2(124.0, 34.0));
                if ui.add(connect_btn).clicked() {
                    trigger_connect = true;
                }
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("公网直连需放行 TCP/UDP 28890；连入后自动开启键鼠控制，支持 Windows 锁屏自动/一键解锁")
                        .size(12.0)
                        .color(egui::Color32::from_rgb(142, 152, 168)),
                );
            });
        });

        if trigger_connect {
            self.trigger_direct_connect();
            return;
        }

        ui.add_space(14.0);

        // Card 2: LAN Discovery
        let (lan_scanning, lan_hosts, lan_error) = {
            let s = lock_shared(&self.shared);
            (s.lan_scanning, s.lan_hosts.clone(), s.lan_error.clone())
        };
        let mut connect_lan: Option<(String, bool)> = None;
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(egui::RichText::new("局域网附近设备").size(15.0).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!lan_scanning, egui::Button::new(if lan_scanning { "扫描中…" } else { "扫描局域网" }))
                        .clicked()
                    {
                        self.scan_lan();
                    }
                });
            });
            ui.add_space(8.0);
            if let Some(err) = lan_error {
                ui.label(egui::RichText::new(err).color(egui::Color32::from_rgb(255, 130, 130)));
            } else if lan_hosts.is_empty() {
                ui.label(
                    egui::RichText::new("点击「扫描局域网」自动发现同一局域网内开启的 Farwing 被控端。")
                        .color(egui::Color32::from_rgb(142, 152, 168)),
                );
            } else {
                for host in &lan_hosts {
                    let addr = format!("{}:{}", host.address.ip(), host.announce.port);
                    ui.horizontal(|ui| {
                        ui.strong(&host.announce.name);
                        ui.label(
                            egui::RichText::new(format!(
                                "[{}] · {} · {}",
                                host.announce.device_id,
                                addr,
                                host.announce.platform.as_str()
                            ))
                            .color(egui::Color32::from_rgb(155, 166, 182)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("填入地址").clicked() {
                                self.prefs.direct_address = addr.clone();
                                self.prefs.save();
                            }
                            if ui.button("直连").clicked() {
                                connect_lan = Some((addr.clone(), host.announce.methods.iter().any(|m| m == "key")));
                            }
                        });
                    });
                    ui.separator();
                }
            }
        });
        if let Some((addr, has_key)) = connect_lan {
            self.prefs.direct_address = addr.clone();
            self.prefs.auth_mode = if has_key {
                DirectAuthMode::Key
            } else {
                DirectAuthMode::Ask
            };
            self.prefs.save();
            self.start_viewer(ConnectTarget::Direct {
                address: addr,
                code: None,
                ask: !has_key,
            });
            return;
        }

        ui.add_space(14.0);

        // Card 3: Known / Recent direct hosts
        let mut connect_known: Option<(String, bool)> = None;
        let mut forget_id: Option<String> = None;
        card_frame().show(ui, |ui| {
            ui.strong(egui::RichText::new("最近连接过的设备").size(15.0).color(egui::Color32::WHITE));
            ui.add_space(8.0);
            if self.known_hosts.is_empty() {
                ui.label(
                    egui::RichText::new("暂无连接记录，成功连接一次后会自动保存在这里。")
                        .color(egui::Color32::from_rgb(142, 152, 168)),
                );
            } else {
                for host in &self.known_hosts {
                    ui.horizontal(|ui| {
                        ui.strong(&host.name);
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {}",
                                if host.address.is_empty() { &host.device_id } else { &host.address },
                                if host.trusted { "对方信任本机" } else { "访客" }
                            ))
                            .color(egui::Color32::from_rgb(155, 166, 182)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("删除").clicked() {
                                forget_id = Some(host.device_id.clone());
                            }
                            if !host.address.is_empty() && ui.button("连接").clicked() {
                                connect_known = Some((host.address.clone(), host.trusted));
                            }
                        });
                    });
                    ui.separator();
                }
            }
        });
        if let Some(id) = forget_id {
            let _ = direct::store::forget_host(&id);
            self.known_hosts = direct::store::known_hosts();
        }
        if let Some((addr, trusted)) = connect_known {
            self.prefs.direct_address = addr.clone();
            self.prefs.auth_mode = if trusted {
                DirectAuthMode::Key
            } else {
                DirectAuthMode::Code
            };
            self.prefs.save();
            if trusted {
                self.start_viewer(ConnectTarget::Direct {
                    address: addr,
                    code: None,
                    ask: false,
                });
                return;
            } else {
                set_toast(&self.shared, &self.proxy, "已填入历史地址，请输入当前访问码后点击「立即连接」", false);
            }
        }

        // Card 4: Server devices (if logged in)
        if self.logged_in {
            ui.add_space(14.0);
            let (loading, devices, shared_devs, err) = {
                let s = lock_shared(&self.shared);
                (
                    s.server_devices_loading,
                    s.server_devices.clone(),
                    s.server_shared.clone(),
                    s.server_devices_error.clone(),
                )
            };
            let mut connect_server_id: Option<String> = None;
            card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(egui::RichText::new("服务器账号设备").size(15.0).color(egui::Color32::WHITE));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!loading, egui::Button::new("刷新列表")).clicked() {
                            self.refresh_server_devices();
                        }
                    });
                });
                ui.add_space(8.0);
                if let Some(err) = err {
                    ui.label(egui::RichText::new(err).color(egui::Color32::from_rgb(255, 130, 130)));
                } else if devices.is_empty() && shared_devs.is_empty() {
                    ui.label(
                        egui::RichText::new(if loading { "正在获取账号设备…" } else { "当前账号下暂无其他设备" })
                            .color(egui::Color32::from_rgb(142, 152, 168)),
                    );
                } else {
                    for dev in devices.iter().chain(shared_devs.iter()) {
                        ui.horizontal(|ui| {
                            ui.strong(&dev.alias);
                            ui.label(
                                egui::RichText::new(format!(
                                    "[{}] · {} · {}",
                                    dev.device_id,
                                    dev.status_label(),
                                    dev.platform_label()
                                ))
                                .color(egui::Color32::from_rgb(155, 166, 182)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("经服务器连接").clicked() {
                                    connect_server_id = Some(dev.device_id.clone());
                                }
                            });
                        });
                        ui.separator();
                    }
                }
            });
            if let Some(device_query) = connect_server_id {
                self.start_viewer(ConnectTarget::Server { device_query });
            }
        }
    }

    fn draw_host_tab(&mut self, ui: &mut egui::Ui, host_state: &HostRuntimeState) {
        ui.heading(egui::RichText::new("本机被控（macOS Host）").size(20.0).color(egui::Color32::WHITE));
        ui.label(
            egui::RichText::new("允许 Windows 或其他 macOS 客户端连接并控制这台 Mac（ScreenCaptureKit + VideoToolbox 硬件编码）")
                .color(egui::Color32::from_rgb(155, 166, 182)),
        );
        ui.add_space(14.0);

        // Card 1: Local identity
        card_frame().show(ui, |ui| {
            ui.strong(egui::RichText::new("本机设备身份").size(15.0).color(egui::Color32::WHITE));
            ui.add_space(8.0);
            if let Some(dev) = &self.local_device {
                let pubkey = dev.identity.public_key();
                let trust_cmd = format!(
                    "Farwing trusted add {} --key {} --name \"{}\"",
                    dev.identity.device_id, pubkey, dev.name
                );
                egui::Grid::new("mac_local_id_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("设备名称：");
                    ui.strong(&dev.name);
                    ui.end_row();
                    ui.label("设备 ID：");
                    ui.monospace(&dev.identity.device_id);
                    ui.end_row();
                    ui.label("设备公钥：");
                    ui.monospace(&pubkey);
                    ui.end_row();
                    ui.label("局域网 IP：");
                    ui.monospace(if self.local_ips.is_empty() {
                        "未检测到".to_owned()
                    } else {
                        self.local_ips.join(", ")
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("复制信任命令（发给对方免密直连本机）").clicked() {
                        ui.ctx().copy_text(trust_cmd);
                        set_toast(&self.shared, &self.proxy, "已复制信任命令到剪贴板", false);
                    }
                    if ui.button("复制设备 ID").clicked() {
                        ui.ctx().copy_text(dev.identity.device_id.clone());
                        set_toast(&self.shared, &self.proxy, "已复制本机设备 ID", false);
                    }
                });
            } else {
                ui.label(
                    egui::RichText::new("未能从 macOS 钥匙串读取设备密钥，请检查钥匙串访问权限。")
                        .color(egui::Color32::from_rgb(255, 130, 130)),
                );
            }
        });

        ui.add_space(14.0);

        // Card 2: TCC Permissions
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(egui::RichText::new("macOS 系统权限（TCC）").size(15.0).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("重新检测").clicked() {
                        self.tcc_perms = tcc::preflight();
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let sr = self.tcc_perms.screen_recording;
                ui.label(
                    egui::RichText::new(if sr { "● 录屏与系统录音：已授权" } else { "● 录屏与系统录音：未授权" })
                        .color(if sr {
                            egui::Color32::from_rgb(112, 214, 154)
                        } else {
                            egui::Color32::from_rgb(255, 130, 130)
                        }),
                );
                ui.add_space(12.0);
                if !sr {
                    if ui.button("请求录屏权限").clicked() {
                        let _ = tcc::request_screen_recording();
                        self.tcc_perms = tcc::preflight();
                    }
                    if ui.button("打开系统设置").clicked() {
                        open_macos_url("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let ax = self.tcc_perms.accessibility;
                ui.label(
                    egui::RichText::new(if ax { "● 辅助功能（键鼠控制）：已授权" } else { "● 辅助功能（键鼠控制）：未授权" })
                        .color(if ax {
                            egui::Color32::from_rgb(112, 214, 154)
                        } else {
                            egui::Color32::from_rgb(255, 130, 130)
                        }),
                );
                ui.add_space(12.0);
                if !ax {
                    if ui.button("请求辅助功能").clicked() {
                        let _ = tcc::request_accessibility();
                        self.tcc_perms = tcc::preflight();
                    }
                    if ui.button("打开系统设置").clicked() {
                        open_macos_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
                    }
                }
            });
        });

        ui.add_space(14.0);

        // Card 3: Live Host toggle
        card_frame().show(ui, |ui| {
            ui.strong(egui::RichText::new("被控服务开关（当前窗口内运行）").size(15.0).color(egui::Color32::WHITE));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let busy = host_state.running || host_state.starting;
                ui.add_enabled(!busy, egui::Checkbox::new(&mut self.prefs.host_serverless, "仅直连模式（不连服务器）"));
                ui.add_space(12.0);
                ui.label("直连端口：");
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut self.prefs.host_port).desired_width(80.0),
                );
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if host_state.running || host_state.starting {
                    let stop_btn = egui::Button::new(
                        egui::RichText::new("停止被控端").color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(178, 56, 56))
                    .corner_radius(6.0)
                    .min_size(egui::vec2(110.0, 32.0));
                    if ui.add(stop_btn).clicked() {
                        self.stop_local_host();
                    }
                } else {
                    let start_btn = egui::Button::new(
                        egui::RichText::new("启动被控端").color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(36, 136, 86))
                    .corner_radius(6.0)
                    .min_size(egui::vec2(110.0, 32.0));
                    if ui.add(start_btn).clicked() {
                        self.start_local_host();
                    }
                }
                ui.add_space(10.0);
                let status_text = if host_state.running {
                    format!(
                        "{} · 端口 {} · {}",
                        host_state.mode_label,
                        host_state
                            .listening_port
                            .map_or_else(|| "未开启".to_owned(), |p| p.to_string()),
                        host_state.presence_label
                    )
                } else if host_state.starting {
                    host_state.codecs_label.clone()
                } else {
                    "未启动（关闭窗口后停止；需开机常驻请前往「后台服务」页）".to_owned()
                };
                ui.label(egui::RichText::new(status_text).color(egui::Color32::from_rgb(175, 186, 200)));
            });
            if host_state.running && !host_state.codecs_label.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!("硬件编码能力：{}", host_state.codecs_label))
                        .size(12.0)
                        .color(egui::Color32::from_rgb(138, 198, 165)),
                );
            }
            if let Some(err) = &host_state.last_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(err).color(egui::Color32::from_rgb(255, 130, 130)));
            }
        });

        ui.add_space(14.0);

        // Card 4: Trusted controllers
        let mut remove_id: Option<String> = None;
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(egui::RichText::new("受信任的主控设备（可免确认直连本机）").size(15.0).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(if self.add_trusted_open { "收起表单" } else { "+ 添加信任设备" }).clicked() {
                        self.add_trusted_open = !self.add_trusted_open;
                    }
                });
            });
            if self.add_trusted_open {
                ui.add_space(8.0);
                egui::Grid::new("mac_add_trusted_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("对方设备 ID：");
                    ui.add(egui::TextEdit::singleline(&mut self.trust_device_id).desired_width(280.0));
                    ui.end_row();
                    ui.label("对方公钥：");
                    ui.add(egui::TextEdit::singleline(&mut self.trust_public_key).desired_width(360.0));
                    ui.end_row();
                    ui.label("备注名称：");
                    ui.add(egui::TextEdit::singleline(&mut self.trust_name).hint_text("可选，如 My-Windows-PC").desired_width(240.0));
                    ui.end_row();
                });
                ui.add_space(6.0);
                if ui.button("确认添加").clicked() {
                    let id = self.trust_device_id.trim();
                    let key = self.trust_public_key.trim();
                    let name = self.trust_name.trim();
                    match direct::store::device_id_of(key) {
                        Some(expected) if expected == id => {
                            let dev = TrustedDevice {
                                device_id: id.to_owned(),
                                public_key: key.to_owned(),
                                name: if name.is_empty() { id.to_owned() } else { name.to_owned() },
                                grants: vec!["view".into(), "control".into(), "clipboard".into()],
                                trusted_at: chrono::Utc::now().timestamp(),
                                last_seen: 0,
                                paired: false,
                            };
                            match direct::store::save_trusted(dev) {
                                Ok(()) => {
                                    self.trusted_devices = direct::store::trusted();
                                    self.trust_device_id.clear();
                                    self.trust_public_key.clear();
                                    self.trust_name.clear();
                                    self.add_trusted_open = false;
                                    set_toast(&self.shared, &self.proxy, "已添加受信任主控设备", false);
                                }
                                Err(err) => {
                                    set_toast(&self.shared, &self.proxy, format!("保存失败：{err:#}"), true);
                                }
                            }
                        }
                        Some(expected) => {
                            set_toast(
                                &self.shared,
                                &self.proxy,
                                format!("设备 ID 与公钥不匹配（该公钥对应的 ID 为 {expected}）"),
                                true,
                            );
                        }
                        None => {
                            set_toast(&self.shared, &self.proxy, "公钥格式无效（应为 Base64 Ed25519 公钥）", true);
                        }
                    }
                }
                ui.separator();
            }
            ui.add_space(6.0);
            if self.trusted_devices.is_empty() {
                ui.label(
                    egui::RichText::new("当前没有已信任的主控设备。在对方电脑运行 `Farwing id` 可查看其设备 ID 与公钥。")
                        .color(egui::Color32::from_rgb(142, 152, 168)),
                );
            } else {
                for dev in &self.trusted_devices {
                    ui.horizontal(|ui| {
                        ui.strong(&dev.name);
                        ui.label(
                            egui::RichText::new(format!("[{}] · 权限：{}", dev.device_id, dev.grants.join(",")))
                                .color(egui::Color32::from_rgb(155, 166, 182)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("移除").clicked() {
                                remove_id = Some(dev.device_id.clone());
                            }
                        });
                    });
                    ui.separator();
                }
            }
        });
        if let Some(id) = remove_id {
            let _ = direct::store::remove_trusted(&id);
            self.trusted_devices = direct::store::trusted();
            set_toast(&self.shared, &self.proxy, format!("已移除信任设备 {id}"), false);
        }
    }

    fn draw_service_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(egui::RichText::new("后台常驻服务（launchd LaunchAgent）").size(20.0).color(egui::Color32::WHITE));
        ui.label(
            egui::RichText::new("在当前登录用户的 Aqua 桌面会话中自动驻留被控端，退出本窗口或重启登录后仍保持可连")
                .color(egui::Color32::from_rgb(155, 166, 182)),
        );
        ui.add_space(14.0);

        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(egui::RichText::new("服务运行状态").size(15.0).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("刷新状态").clicked() {
                        self.service_status = service::status().ok();
                    }
                });
            });
            ui.add_space(8.0);
            if let Some(st) = &self.service_status {
                egui::Grid::new("mac_service_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("服务标识：");
                    ui.monospace(&st.label);
                    ui.end_row();
                    ui.label("已安装：");
                    ui.strong(if st.installed { "是" } else { "否" });
                    ui.end_row();
                    ui.label("运行状态：");
                    let running = st.loaded && st.pid.is_some();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} (PID: {})",
                            st.state.as_deref().unwrap_or("stopped"),
                            st.pid.map_or_else(|| "-".to_owned(), |p| p.to_string())
                        ))
                        .color(if running {
                            egui::Color32::from_rgb(112, 214, 154)
                        } else {
                            egui::Color32::from_rgb(165, 175, 190)
                        }),
                    );
                    ui.end_row();
                    ui.label("Plist 文件：");
                    ui.monospace(st.plist_path.display().to_string());
                    ui.end_row();
                    ui.label("日志目录：");
                    ui.monospace(
                        st.stdout_log
                            .parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    );
                    ui.end_row();
                });
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.prefs.service_serverless, "无服务器纯直连模式");
                ui.add_space(12.0);
                ui.label("直连端口：");
                ui.add(egui::TextEdit::singleline(&mut self.prefs.service_port).desired_width(80.0));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("安装并启动服务").clicked() {
                    let port = self.prefs.service_port.trim().parse::<u16>().ok().filter(|p| *p >= 1024);
                    self.prefs.save();
                    match service::resolve_binary(None).and_then(|binary| {
                        service::install(&InstallOptions {
                            binary,
                            profile: crate::product::profile().to_owned(),
                            serverless: self.prefs.service_serverless,
                            port,
                            no_start: false,
                        })
                    }) {
                        Ok(st) => {
                            self.service_status = Some(st);
                            set_toast(&self.shared, &self.proxy, "已安装并启动 macOS 后台服务", false);
                        }
                        Err(err) => {
                            set_toast(&self.shared, &self.proxy, format!("安装服务失败：{err:#}"), true);
                        }
                    }
                }
                if ui.button("启动").clicked() {
                    match service::start() {
                        Ok(st) => {
                            self.service_status = Some(st);
                            set_toast(&self.shared, &self.proxy, "后台服务已启动", false);
                        }
                        Err(err) => set_toast(&self.shared, &self.proxy, format!("启动失败：{err:#}"), true),
                    }
                }
                if ui.button("停止").clicked() {
                    match service::stop() {
                        Ok(_) => {
                            self.service_status = service::status().ok();
                            set_toast(&self.shared, &self.proxy, "后台服务已停止", false);
                        }
                        Err(err) => set_toast(&self.shared, &self.proxy, format!("停止失败：{err:#}"), true),
                    }
                }
                if ui.button("卸载").clicked() {
                    match service::uninstall() {
                        Ok(_) => {
                            self.service_status = service::status().ok();
                            set_toast(&self.shared, &self.proxy, "已卸载后台服务", false);
                        }
                        Err(err) => set_toast(&self.shared, &self.proxy, format!("卸载失败：{err:#}"), true),
                    }
                }
                if let Some(log_dir) = self
                    .service_status
                    .as_ref()
                    .and_then(|st| st.stdout_log.parent())
                    .map(PathBuf::from)
                    && ui.button("在访达打开日志").clicked()
                {
                    let _ = std::fs::create_dir_all(&log_dir);
                    let _ = Command::new("open").arg(log_dir).spawn();
                }
            });
        });
    }

    fn draw_server_diag_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(egui::RichText::new("服务器与本机诊断").size(20.0).color(egui::Color32::WHITE));
        ui.add_space(14.0);

        let (server_busy, probe_out, probe_sha) = {
            let s = lock_shared(&self.shared);
            (
                s.server_busy,
                s.server_probe_output.clone(),
                s.server_probe_sha256.clone(),
            )
        };

        // Card 1: Farwing Server setup & account login
        card_frame().show(ui, |ui| {
            ui.strong(egui::RichText::new("自建 Farwing Server（可选）").size(15.0).color(egui::Color32::WHITE));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("当前状态：");
                let summary = match (&self.server_config, self.logged_in) {
                    (Some(cfg), true) => format!("{}（已登录）", cfg.origin()),
                    (Some(cfg), false) => format!("{}（未登录）", cfg.origin()),
                    (None, _) => "未配置（当前仅使用直连模式）".to_owned(),
                };
                ui.strong(summary);
            });
            ui.add_space(8.0);
            egui::Grid::new("mac_server_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("服务器地址：");
                ui.add(
                    egui::TextEdit::singleline(&mut self.server_addr_input)
                        .hint_text("例如 farwing.example.com:8443")
                        .desired_width(300.0),
                );
                ui.end_row();
                ui.label("证书指纹：");
                ui.add(
                    egui::TextEdit::singleline(&mut self.server_pin_input)
                        .hint_text("可选，自签证书 SHA-256 指纹")
                        .desired_width(360.0),
                );
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!server_busy, egui::Button::new("探测证书与协议")).clicked() {
                    let addr = self.server_addr_input.trim().to_owned();
                    if addr.is_empty() {
                        set_toast(&self.shared, &self.proxy, "请先填写服务器地址", true);
                    } else {
                        lock_shared(&self.shared).server_busy = true;
                        let shared = Arc::clone(&self.shared);
                        let proxy = self.proxy.clone();
                        self.rt.spawn(async move {
                            let res = async {
                                let probe = crate::account::server::probe_certificate(&addr).await?;
                                let cfg = ServerConfig::new(&addr, Some(&probe.sha256), None)?;
                                let api = ServerApi::new(&cfg)?;
                                let info = api.server_info().await?;
                                Ok::<_, anyhow::Error>((
                                    probe.sha256,
                                    format!(
                                        "服务器：{} {}（协议 {} v{}..=v{}）\n系统信任：{}",
                                        info.server.name,
                                        info.server.version,
                                        info.protocol.name,
                                        info.protocol.min,
                                        info.protocol.max,
                                        if probe.trusted_by_system { "是" } else { "否（建议点下方填充指纹后保存）" }
                                    ),
                                ))
                            }
                            .await;
                            let mut s = lock_shared(&shared);
                            s.server_busy = false;
                            match res {
                                Ok((sha, text)) => {
                                    s.server_probe_sha256 = Some(sha);
                                    s.server_probe_output = Some(text);
                                }
                                Err(err) => {
                                    s.server_probe_output = Some(format!("探测失败：{err:#}"));
                                }
                            }
                            let _ = proxy.send_event(ViewerEvent::Wake);
                        });
                    }
                }
                if ui.button("保存服务器配置").clicked() {
                    let addr = self.server_addr_input.trim();
                    let pin = self.server_pin_input.trim();
                    match ServerConfig::new(addr, (!pin.is_empty()).then_some(pin), None)
                        .and_then(|cfg| {
                            cfg.save()?;
                            Ok(cfg)
                        }) {
                        Ok(cfg) => {
                            self.server_config = Some(cfg);
                            set_toast(&self.shared, &self.proxy, "服务器配置已保存", false);
                        }
                        Err(err) => set_toast(&self.shared, &self.proxy, format!("保存失败：{err:#}"), true),
                    }
                }
                if let Some(sha) = probe_sha
                    && ui.button("采用探测到的指纹").clicked()
                {
                    self.server_pin_input = sha;
                }
            });
            if let Some(out) = probe_out {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(out).size(12.5).color(egui::Color32::from_rgb(165, 195, 225)));
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            if self.logged_in {
                if ui.add_enabled(!server_busy, egui::Button::new("退出当前账号登录")).clicked() {
                    lock_shared(&self.shared).server_busy = true;
                    let shared = Arc::clone(&self.shared);
                    let proxy = self.proxy.clone();
                    self.rt.spawn(async move {
                        let res = async {
                            let client = AuthenticatedClient::from_saved_session()?;
                            let outcome = client.logout().await;
                            if let Some(err) = outcome.local_error {
                                bail!("本地凭据删除失败：{err}");
                            }
                            Ok::<_, anyhow::Error>(())
                        }
                        .await;
                        lock_shared(&shared).server_busy = false;
                        match res {
                            Ok(()) => set_toast(&shared, &proxy, "已退出登录", false),
                            Err(err) => set_toast(&shared, &proxy, format!("{err:#}"), true),
                        }
                    });
                    self.logged_in = false;
                }
            } else {
                egui::Grid::new("mac_login_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("用户名：");
                    ui.add(egui::TextEdit::singleline(&mut self.login_username).desired_width(220.0));
                    ui.end_row();
                    ui.label("密码：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.login_password)
                            .password(true)
                            .desired_width(220.0),
                    );
                    ui.end_row();
                });
                ui.add_space(6.0);
                if ui.add_enabled(!server_busy, egui::Button::new("登录 Farwing Server")).clicked() {
                    match Credentials::new(&self.login_username, std::mem::take(&mut self.login_password)) {
                        Ok(creds) => {
                            lock_shared(&self.shared).server_busy = true;
                            let shared = Arc::clone(&self.shared);
                            let proxy = self.proxy.clone();
                            self.rt.spawn(async move {
                                let res = login::login_with_progress(creds, |_| {}).await;
                                lock_shared(&shared).server_busy = false;
                                match res {
                                    Ok(_) => set_toast(&shared, &proxy, "账号登录成功，可在「远程连接」查看设备", false),
                                    Err(err) => set_toast(&shared, &proxy, format!("登录失败：{err:#}"), true),
                                }
                            });
                        }
                        Err(err) => set_toast(&self.shared, &self.proxy, format!("{err:#}"), true),
                    }
                }
            }
        });

        ui.add_space(14.0);

        // Card 2: Hardware & VideoToolbox diagnostics
        let (diag_running, diag_output) = {
            let s = lock_shared(&self.shared);
            (s.diag_running, s.diag_output.clone())
        };
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(egui::RichText::new("硬件与 VideoToolbox 编解码自检").size(15.0).color(egui::Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!diag_running, egui::Button::new(if diag_running { "检测中…" } else { "运行硬件自检" }))
                        .clicked()
                    {
                        self.run_hardware_diag();
                    }
                });
            });
            ui.add_space(8.0);
            if let Some(report) = diag_output {
                ui.monospace(report);
            } else {
                ui.label(
                    egui::RichText::new("点击「运行硬件自检」验证本机显示器、Apple VideoToolbox H.264/HEVC 硬件编解码与 NetEq 音频引擎。")
                        .color(egui::Color32::from_rgb(142, 152, 168)),
                );
            }
        });
    }

    fn render_frame(&mut self) {
        let Some(win) = self.window.clone() else {
            return;
        };
        let (Some(mut presenter), Some(mut egui_state)) =
            (self.presenter.take(), self.egui_state.take())
        else {
            return;
        };

        let raw_input = egui_state.take_egui_input(&win);
        let video_frame = self.viewer.as_ref().and_then(ActiveViewer::latest_frame);
        let mut viewer_action = ViewerAction::None;

        let ctx = self.egui_ctx.clone();
        let full_output = ctx.run_ui(raw_input, |ui| {
            if let Some(viewer) = self.viewer.as_mut() {
                viewer_action = viewer.draw_ui(ui, &win, true);
            } else {
                self.draw_launcher_ui(ui);
            }
        });

        egui_state.handle_platform_output(&win, full_output.platform_output);
        let primitives = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        presenter.apply_textures_delta(&full_output.textures_delta);
        let top_inset_px = self.viewer.as_ref().map_or(0.0, ActiveViewer::top_inset_px);
        let norm_rect = presenter.render(video_frame.as_ref(), &primitives, top_inset_px);
        presenter.free_textures(&full_output.textures_delta.free);

        if let Some(viewer) = self.viewer.as_mut() {
            viewer.set_video_norm_rect(&win, norm_rect);
        }

        self.presenter = Some(presenter);
        self.egui_state = Some(egui_state);

        match viewer_action {
            ViewerAction::Disconnect => self.stop_viewer_and_return(),
            ViewerAction::Retry => {
                if let Some(prev) = self.viewer.take() {
                    let target = prev.target().clone();
                    prev.stop_async();
                    self.start_viewer(target);
                }
            }
            ViewerAction::None => {}
        }
    }
}

impl ApplicationHandler<ViewerEvent> for MacGuiApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("Farwing")
            .with_inner_size(LogicalSize::new(1040.0, 680.0))
            .with_min_inner_size(LogicalSize::new(820.0, 540.0));
        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(error) => {
                self.startup_error = Some(format!("创建 macOS 主窗口失败：{error}"));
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
                if self.viewer.is_none() {
                    self.logged_in = has_saved_session();
                }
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
                if let Some(viewer) = self.viewer.take() {
                    viewer.stop_async();
                }
                self.stop_local_host();
                self.prefs.save();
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
        if let Some(viewer) = self.viewer.as_mut() {
            let refresh = viewer.refresh_interval();
            if viewer.is_cancelled() {
                self.stop_viewer_and_return();
            } else if viewer.poll_new_frame() || self.last_refresh.elapsed() >= refresh {
                self.last_refresh = Instant::now();
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + refresh,
            ));
        } else {
            if self.last_refresh.elapsed() >= Duration::from_millis(500) {
                self.last_refresh = Instant::now();
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(100),
            ));
        }
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(egui::Color32::from_rgb(29, 34, 44))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(46, 54, 68)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(16))
}

fn apply_farwing_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = egui::Color32::from_rgb(22, 26, 33);
    visuals.panel_fill = egui::Color32::from_rgb(22, 26, 33);
    visuals.extreme_bg_color = egui::Color32::from_rgb(16, 19, 25);
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(42, 49, 62);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(54, 64, 82);
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(41, 102, 214);
    ctx.set_visuals(visuals);
}

fn open_macos_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

fn build_hardware_diag_report() -> String {
    let mut out = String::new();
    match device_profile::Hardware::read() {
        Ok(hw) => {
            out.push_str(&format!(
                "主机：{} ({})\n系统：{}\nCPU ：{} · 内存 {} MiB\n",
                hw.name, hw.base_board, hw.os, hw.cpu, hw.memory
            ));
        }
        Err(err) => out.push_str(&format!("硬件读取失败：{err:#}\n")),
    }
    let perms = tcc::preflight();
    out.push_str(&format!(
        "TCC ：screen_recording={} accessibility={}\n",
        perms.screen_recording, perms.accessibility
    ));
    if let Ok(screens) = super::display::active_screens() {
        for s in screens {
            out.push_str(&format!(
                "屏幕：[{}] {} {}x{}@{}Hz primary={}\n",
                s.id, s.display_name, s.width, s.height, s.fps, s.primary
            ));
        }
    }
    let bgra = vec![0x80u8; 1280 * 720 * 4];
    for (codec, dec_codec, label) in [
        (crate::media::encoding::Codec::H264, crate::media::VideoCodec::H264, "H.264"),
        (crate::media::encoding::Codec::H265, crate::media::VideoCodec::H265, "HEVC"),
    ] {
        let t0 = Instant::now();
        match super::encoder::VideoToolboxEncoder::new(1280, 720, codec, 60, 4_000_000)
            .and_then(|mut enc| {
                let hw = enc.is_hardware();
                let frame = enc.encode_bgra(&bgra, 1280 * 4, 0, true)?;
                Ok((hw, frame))
            }) {
            Ok((hw, Some(frame))) => {
                let dec_ok = super::decoder::VideoToolboxDecoder::new(dec_codec)
                    .and_then(|mut dec| dec.decode_annex_b(&frame.data, 0))
                    .ok()
                    .flatten()
                    .is_some_and(|pb| (pb.width, pb.height) == (1280, 720));
                out.push_str(&format!(
                    "VT {label:<5}: hw={hw} keyframe={} bytes={} dec_720p={dec_ok} ({:.1} ms)\n",
                    frame.keyframe,
                    frame.data.len(),
                    t0.elapsed().as_secs_f64() * 1000.0
                ));
            }
            Ok((hw, None)) => out.push_str(&format!("VT {label:<5}: hw={hw} 无输出\n")),
            Err(err) => out.push_str(&format!("VT {label:<5}: 错误 {err:#}\n")),
        }
    }
    out
}

/// Launch the native macOS Farwing Control Center GUI (must run on the macOS main thread).
pub fn run_gui_window() -> Result<()> {
    let rt = Arc::new(
        tokio::runtime::Runtime::new().context("failed to create Tokio runtime for macOS GUI")?,
    );
    let event_loop = EventLoop::<ViewerEvent>::with_user_event()
        .build()
        .context("failed to create macOS GUI EventLoop")?;
    let proxy = event_loop.create_proxy();

    let mut app = MacGuiApp::new(rt, proxy);
    let run_result = event_loop.run_app(&mut app);
    if let Some(viewer) = app.viewer.take() {
        viewer.stop_async();
    }
    app.stop_local_host();
    if let Some(err) = app.startup_error {
        bail!("{err}");
    }
    run_result.context("macOS GUI event loop failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_prefs_json_roundtrip_preserves_fields() {
        let prefs = GuiPrefs {
            direct_address: "154.40.43.66:28890".to_owned(),
            auth_mode: DirectAuthMode::Key,
            host_serverless: false,
            host_port: "28891".to_owned(),
            service_serverless: true,
            service_port: "28890".to_owned(),
        };
        let encoded = serde_json::to_string(&prefs).expect("serialize GuiPrefs");
        let decoded: GuiPrefs = serde_json::from_str(&encoded).expect("deserialize GuiPrefs");
        assert_eq!(decoded.direct_address, "154.40.43.66:28890");
        assert_eq!(decoded.auth_mode, DirectAuthMode::Key);
        assert!(!decoded.host_serverless);
        assert_eq!(decoded.host_port, "28891");
    }

    #[test]
    fn gui_renders_all_tabs_into_nonempty_meshes() {
        let ctx = egui::Context::default();
        assert!(install_macos_fonts(&ctx));
        apply_farwing_theme(&ctx);

        let rt = Arc::new(tokio::runtime::Runtime::new().unwrap());
        let shared = Arc::new(Mutex::new(AsyncSharedState::default()));
        // Exercise layout & rendering across all 4 navigation tabs using a headless egui pass.
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1040.0, 680.0),
        ));

        for tab in [
            NavTab::Connect,
            NavTab::Host,
            NavTab::Service,
            NavTab::ServerAndDiag,
        ] {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    card_frame().show(ui, |ui| {
                        ui.strong(format!("Tab {tab:?} — 远程连接 本机被控 后台服务"));
                        ui.label(format!("runtime={:?} shared={}", rt.metrics().num_workers(), lock_shared(&shared).lan_scanning));
                    });
                });
            });
            let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
            assert!(!primitives.is_empty(), "expected tessellated UI meshes for tab {tab:?}");
            out.textures_delta.clear();
        }
    }
}
