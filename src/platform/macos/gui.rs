//! Native macOS Control Center GUI (`winit` + `MetalPresenter` + `egui`).
//!
//! Launches when opening `Farwing.app` (no subcommand) or running `Farwing gui`.
//! Combines the launcher/control panels (Direct/LAN/Server connect, local Host,
//! Trusted devices, TCC permissions, `launchd` LaunchAgent, Server & hardware
//! diagnostics) with seamless transition into the embedded zero-copy Metal
//! [`ActiveViewer`] remote desktop canvas.
// These Windows view modules are pure egui. Compile the same source here so
// typography, interaction and capability glyphs stay identical on both platforms.
#[path = "../../application/app/view/assist_components.rs"]
mod assist_components;
#[path = "../../application/app/view/cards.rs"]
mod cards;
#[path = "gui_devices.rs"]
mod gui_devices;
#[path = "gui_host.rs"]
mod gui_host;
#[path = "gui_ipc.rs"]
mod gui_ipc;
#[path = "gui_records.rs"]
mod gui_records;
#[path = "gui_settings.rs"]
mod gui_settings;
#[path = "gui_widgets.rs"]
mod widgets;

use super::{
    CONTROL_CENTER_MIN, device_profile,
    metal_view::MetalPresenter,
    service::{self, InstallOptions, ServiceStatus},
    tcc::{self, Permissions},
    tr,
    tray::{MacTray, TrayAction},
    viewer::{
        ActiveViewer, ConnectTarget, ViewerAction, ViewerDefaults, ViewerEvent, install_macos_fonts,
    },
    webview_bridge::MacWebView,
};
use crate::account::{
    api::{DeviceInfo, ServerApi},
    auth::{CredentialStores, SessionStore as _},
    client::AuthenticatedClient,
    login::{self, Credentials},
    server::{ProfileServer as _, ServerConfig},
};
use crate::i18n::t;
use crate::session::{
    host_client::HostClient,
    presence::{ActivePresence, PresenceEvent, PresenceMode, PresenceState},
};
use crate::transport::direct::{
    self, LocalDevice,
    lan::Found,
    store::{KnownHost, TrustedDevice},
};
use crate::ui::theme::{ACCENT as BLUE, AMBER, BG, GREEN, LINE, MUTED, SIDEBAR, SURFACE, TEXT};
use crate::ui::{branding, controls, theme};
use anyhow::{Context, Result, bail};
use assist_components::glyph;
use controls::dialog_frame;
use egui::{Align, Color32, FontId, RichText, Sense, Stroke, vec2};
use gui_devices::{ConnectionRecordStore, DeviceTab, RecentMetaStore};
use gui_settings::SettingsTab;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use widgets::*;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowAttributes, WindowId},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// Every device to connect to, and the connect bar.
    Devices,
    /// Who may connect to this device.
    ThisDevice,
    /// Connections and account events.
    Records,
    /// The account's notifications and which it receives.
    Notices,
    Settings,
}
impl Page {
    fn title(self) -> &'static str {
        let text = t();
        match self {
            Self::Devices => text.center.page_devices,
            Self::ThisDevice => text.center.page_this_device,
            Self::Records => text.records.page,
            Self::Notices => text.notices.page,
            Self::Settings => text.common.settings,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
enum DirectAuthMode {
    #[default]
    Code,
    Key,
    Ask,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct GuiPrefs {
    direct_address: String,
    auth_mode: DirectAuthMode,
    host_serverless: bool,
    host_port: String,
    service_serverless: bool,
    service_port: String,
    minimize_to_tray: bool,
    default_swap_cmd_ctrl: bool,
    default_invert_scroll: bool,
    default_relative_mouse: bool,
    default_codec: String,
    default_quality: String,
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
            minimize_to_tray: true,
            default_swap_cmd_ctrl: true,
            default_invert_scroll: false,
            default_relative_mouse: false,
            default_codec: "auto".into(),
            default_quality: "auto".into(),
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
        if let Some(path) = Self::path() {
            let _ = crate::storage::write(&path, self);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct HostRuntimeState {
    running: bool,
    starting: bool,
    mode_label: (&'static str, &'static str),
    listening_port: Option<u16>,
    codecs_label: String,
    presence_label: (&'static str, &'static str),
    last_error: Option<String>,
}

#[derive(Default)]
struct AsyncSharedState {
    toast: Option<(String, bool, Instant)>,
    lan_scanning: bool,
    lan_hosts: Vec<Found>,
    lan_error: Option<String>,
    account_generation: u64,
    server_devices_loading: bool,
    server_devices: Vec<DeviceInfo>,
    server_shared: Vec<DeviceInfo>,
    server_devices_error: Option<String>,
    server_busy: bool,
    saved_server: Option<ServerConfig>,
    power_busy: bool,
    host_handle: Option<crate::features::host::Handle>,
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

/// Read the current server's saved account without starting a
/// Tokio-backed [`AuthenticatedClient`] (safe to call on the AppKit main thread).
fn saved_account(server: Option<&ServerConfig>) -> Option<(String, String)> {
    let key = server?.key();
    CredentialStores::for_profile()
        .sessions()
        .ok()
        .and_then(|store| store.load().ok())
        .flatten()
        .filter(|session| session.server() == key)
        .map(|session| (session.user_id().to_owned(), session.username().to_owned()))
}

struct MacGuiApp {
    rt: Arc<tokio::runtime::Runtime>,
    proxy: EventLoopProxy<ViewerEvent>,
    shared: Arc<Mutex<AsyncSharedState>>,
    host_cancel: Option<CancellationToken>,
    viewer: Option<ActiveViewer>,
    tray: Option<MacTray>,
    tray_keys: Vec<String>,
    force_quit: bool,
    window: Option<Arc<Window>>,
    presenter: Option<MetalPresenter>,
    webview: Option<MacWebView>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    startup_error: Option<String>,
    last_refresh: Instant,

    // Navigation & form state
    page: Page,
    settings_tab: SettingsTab,
    device_tab: DeviceTab,
    device_search: String,
    last_scan: Option<Instant>,
    server_dialog: bool,
    access_editor: bool,
    show_code: bool,
    custom_code: String,
    editing_trusted: Option<String>,
    prefs: GuiPrefs,
    access_code: String,
    local_device: Option<LocalDevice>,
    local_ips: Vec<String>,
    tcc_perms: Permissions,
    trusted_devices: Vec<TrustedDevice>,
    known_hosts: Vec<KnownHost>,
    recents: RecentMetaStore,
    records: ConnectionRecordStore,
    history: gui_records::RecordsUi,
    details: Option<String>,
    confirm_power: Option<(DeviceInfo, crate::account::power::PowerAction)>,
    record_search: String,
    export: Option<crate::diagnostics::bundle::Task>,
    export_result: Option<Result<PathBuf, String>>,
    language: crate::i18n::Choice,
    idle_host: Option<crate::features::host::Handle>,
    service_status: Option<ServiceStatus>,
    server_config: Option<ServerConfig>,
    account: Option<(String, String)>,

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

        let prefs = GuiPrefs::load();
        let local_device = direct::local_device().ok();
        let local_ips: Vec<String> = device_profile::lan_ipv4_addresses()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        let tcc_perms = tcc::preflight();
        let trusted_devices = direct::store::trusted();
        let known_hosts = direct::store::known_hosts();
        let mut recents = RecentMetaStore::load();
        recents.merge_known(&known_hosts);
        let service_status = service::status().ok();
        let server_config = ServerConfig::load().ok().flatten();
        let account = saved_account(server_config.as_ref());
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
            tray: None,
            tray_keys: Vec::new(),
            force_quit: false,
            window: None,
            presenter: None,
            webview: None,
            egui_ctx,
            egui_state: None,
            startup_error: None,
            last_refresh: Instant::now(),
            page: Page::Devices,
            settings_tab: SettingsTab::Account,
            device_tab: DeviceTab::initial(account.is_some()),
            device_search: String::new(),
            last_scan: None,
            server_dialog: false,
            access_editor: false,
            show_code: false,
            custom_code: String::new(),
            editing_trusted: None,
            prefs,
            access_code: String::new(),
            local_device,
            local_ips,
            tcc_perms,
            trusted_devices,
            known_hosts,
            recents,
            records: ConnectionRecordStore::load(),
            history: Default::default(),
            details: None,
            confirm_power: None,
            record_search: String::new(),
            export: None,
            export_result: None,
            language: crate::i18n::choice(),
            idle_host: None,
            service_status,
            server_config,
            account,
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
        if app.account.is_some() {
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
        self.recents.merge_known(&self.known_hosts);
        self.sync_tray();
        self.service_status = service::status().ok();
        self.sync_account(ServerConfig::load().ok().flatten());
    }

    fn sync_account(&mut self, server: Option<ServerConfig>) {
        let account = saved_account(server.as_ref());
        let changed =
            self.server_config.as_ref().map(|s| s.key()) != server.as_ref().map(|s| s.key());
        self.server_config = server;
        if self.account == account && !changed {
            return;
        }
        self.account = account;
        self.history = Default::default();
        self.idle_host = None;
        self.device_tab = DeviceTab::initial(self.account.is_some());
        self.device_search.clear();
        self.confirm_power = None;
        {
            let mut state = lock_shared(&self.shared);
            state.server_devices.clear();
            state.server_shared.clear();
            state.server_devices_error = None;
            state.server_devices_loading = false;
            state.account_generation += 1;
        }
        if self.account.is_some() {
            self.server_dialog = false;
            self.refresh_server_devices();
        }
    }

    fn start_viewer(&mut self, target: ConnectTarget) {
        if self.viewer.is_some() {
            self.stop_viewer_and_return();
        }
        self.record_launch(&target);
        let label = target.display_label();
        match ActiveViewer::start_with_defaults(target, self.proxy.clone(), self.prefs.viewer_defaults()) {
            Ok(viewer) => {
                if let Some(wv) = self.webview.as_mut() {
                    wv.set_visible(false);
                }
                if let Some(win) = &self.window {
                    win.set_title(&format!("Farwing — {label}"));
                    win.request_redraw();
                }
                self.viewer = Some(viewer);
            }
            Err(error) => {
                self.update_record(true);
                set_toast(&self.shared, &self.proxy, format!("{} {error:#}", tr("启动连接失败", "Connection failed")), true);
            }
        }
    }

    fn stop_viewer_and_return(&mut self) {
        self.update_record(true);
        if let Some(mut viewer) = self.viewer.take() {
            if let Some(win) = &self.window {
                viewer.restore_window(win, true);
            }
            viewer.stop_async();
        }
        if let Some(win) = &self.window {
            if win.fullscreen().is_some() {
                win.set_fullscreen(None);
            }
            win.set_cursor(winit::window::CursorIcon::Default);
            win.set_cursor_visible(true);
            win.set_title(&(t().app.window_title)(crate::APP_NAME));
            win.request_redraw();
        }
        self.unlock_loaded_key.clear();
        self.unlock_password_input.clear();
        self.unlock_has_saved=false;
        self.refresh_local_snapshots();
        if let Some(wv) = self.webview.as_mut() {
            wv.set_visible(true);
        }
        self.push_webview_state();
    }

    fn scan_lan(&mut self) {
        {
            let mut s = lock_shared(&self.shared);
            if s.lan_scanning {
                return;
            }
            self.last_scan = Some(Instant::now());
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
                Err(error) => s.lan_error = Some(format!("{} {error:#}", tr("局域网发现失败", "LAN discovery failed"))),
            }
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn refresh_server_devices(&mut self) {
        self.confirm_power = None;
        let generation = {
            let mut s = lock_shared(&self.shared);
            if s.server_devices_loading {
                return;
            }
            s.server_devices_loading = true;
            s.server_devices_error = None;
            s.account_generation
        };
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
            if generation != s.account_generation { return; }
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
            Ok(p) if crate::transport::nat::settings::DIRECT_PORTS.contains(&p) => p,
            _ => {
                set_toast(&self.shared, &self.proxy, (t().session.direct_port_range)(1024,65000), true);
                return;
            }
        };
        self.prefs.save();
        self.idle_host = None;
        let serverless = self.prefs.host_serverless;
        let cancel = CancellationToken::new();
        self.host_cancel = Some(cancel.clone());
        {
            let mut s = lock_shared(&self.shared);
            s.host = HostRuntimeState {
                running: false,
                starting: true,
                mode_label: Default::default(),
                listening_port: None,
                codecs_label: tr("正在预检 VideoToolbox 硬件编码…", "Checking VideoToolbox hardware encoding…").to_owned(),
                presence_label: ("启动中…", "Starting…"),
                last_error: None,
            };
        }
        self.sync_tray();
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result: Result<()> = async {
                let mut nat = crate::transport::nat::settings::current();
                nat.direct = true;
                nat.direct_port = port;
                if !serverless {
                    nat.serverless = false;
                }
                crate::transport::nat::settings::save(nat)?;

                let client = if serverless {
                    HostClient::local()?
                } else {
                    match AuthenticatedClient::from_saved_session() {
                        Ok(account) => HostClient::signed_in(Arc::new(account)),
                        Err(_) => HostClient::local()?,
                    }
                };
                lock_shared(&shared).host_handle = Some(client.host.clone());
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
                            format!("{} {error:#}", tr("预检警告（连接时重试）", "Preflight failed, retrying at connection"));
                    }
                }
                if cancel.is_cancelled() {
                    return Ok(());
                }

                let mode_label = if client.offline() {
                    ("无服务器直连模式", "Direct only")
                } else {
                    ("服务器 + 直连双通道模式", "Server and direct")
                };
                let presence = ActivePresence::start_host(client.clone(), PresenceMode::current());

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
                        ("直连监听中，等待主控端接入", "Listening for direct connections")
                    } else {
                        ("正在连接服务器…", "Connecting to server…")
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
                                        s.host.presence_label = ("已在线（服务器 + 直连）", "Online (server and direct)");
                                        changed = true;
                                    }
                                    PresenceEvent::State(PresenceState::Reconnecting) => {
                                        s.host.presence_label = ("正在重连服务器（直连仍可用）…", "Reconnecting to server (direct available)…");
                                        changed = true;
                                    }
                                    PresenceEvent::State(PresenceState::Offline) => {
                                        s.host.presence_label = ("纯直连监听中", "Direct listener active");
                                        changed = true;
                                    }
                                    PresenceEvent::Warning(w) => {
                                        s.host.last_error = Some(w);
                                        changed = true;
                                    }
                                    PresenceEvent::AccountEnded => {
                                        s.host.presence_label = ("账号会话已结束", "Account session ended");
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
            s.host_handle = None;
            if let Err(error) = result {
                s.host.last_error = Some(format!("{} {error:#}", tr("被控端启动失败", "Host failed to start")));
            }
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }

    fn stop_local_host(&mut self) {
        if let Some(cancel) = &self.host_cancel {
            cancel.cancel();
        }
    }

    fn sync_tray(&mut self) {
        if let Some(tray) = &self.tray {
            let (keys, labels): (Vec<_>, Vec<_>) = self.recents.tray_items().into_iter().unzip();
            self.tray_keys = keys;
            tray.update(self.host_cancel.is_some(), &labels);
        }
    }

    fn show_window(&self) {
        if let Some(win) = &self.window {
            win.set_visible(true);
            win.set_minimized(false);
            win.focus_window();
            win.request_redraw();
        }
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        self.force_quit = true;
        if self.viewer.is_some() {
            self.update_record(true);
            if let Some(viewer) = self.viewer.take() {
                viewer.stop_async();
            }
        }
        self.stop_local_host();
        self.webview = None;
        self.tray = None;
        self.prefs.save();
        event_loop.exit();
    }

    fn run_hardware_diag(&mut self) {
        {
            let mut s = lock_shared(&self.shared);
            if s.diag_running {
                return;
            }
            s.diag_running = true;
            s.diag_output = Some(tr("正在检测硬件与 VideoToolbox H.264/HEVC 编解码…", "Testing hardware and VideoToolbox H.264/HEVC…").to_owned());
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
        let host = lock_shared(&self.shared).host.clone();
        self.status_bar(ui, &host);
        self.navigation(ui, &host);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin {
                left: 28,
                right: 28,
                top: 24,
                bottom: 0,
            }))
            .show(ui, |ui| {
                if !self.server_dialog {
                    self.feedback(ui);
                }
                match self.page {
                    Page::Devices => self.draw_devices(ui),
                    Page::ThisDevice => self.draw_host(ui, &host),
                    Page::Settings => self.draw_settings(ui),
                    Page::Records => self.draw_records(ui),
                    Page::Notices => {
                        cards::page_header(ui, Page::Notices.title(), "", |_| {});
                        if self.account.is_none() {
                            self.locked_card(ui);
                        } else {
                            empty(ui, tr("暂无通知", "No notifications"));
                        }
                    }
                }
            });
        if self.server_dialog {
            self.server_modal(ui.ctx());
        }
        self.host_request(ui.ctx());
    }

    fn feedback(&self, ui: &mut egui::Ui) {
        let toast = lock_shared(&self.shared).toast.clone();
        if let Some((message, error, at)) = toast
            && at.elapsed() < Duration::from_secs(6)
        {
            cards::banner(
                ui,
                &message,
                if error {
                    cards::Tone::Warning
                } else {
                    cards::Tone::Success
                },
            );
        }
    }

    fn locked_card(&mut self, ui: &mut egui::Ui) {
        let (reason, action) = if self.server_config.is_none() {
            (t().center.status_no_server, t().center.status_set_up_server)
        } else {
            (t().common.signed_out, t().common.sign_in)
        };
        if cards::locked(ui, reason, None, false, &[action]).is_some() {
            self.server_dialog = true;
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, host: &HostRuntimeState) {
        let panel = egui::Panel::bottom("center-status")
            .resizable(false)
            .exact_size(30.0)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.horizontal_centered(|ui| {
                    let (status, color) = if self.server_config.is_none() {
                        (t().center.status_no_server, MUTED)
                    } else if self.account.is_none() {
                        (t().common.signed_out, MUTED)
                    } else if lock_shared(&self.shared).server_devices_error.is_some() {
                        (t().center.status_unreachable, AMBER)
                    } else {
                        (tr("在线", "Online"), GREEN)
                    };
                    dot(ui, color);
                    ui.label(RichText::new(status).size(theme::TINY).color(TEXT));
                    if let Some(server) = &self.server_config {
                        ui.add_sized(
                            [(ui.available_width() - 260.0).clamp(60.0, 320.0), 20.0],
                            egui::Label::new(
                                RichText::new(server.origin().trim_start_matches("https://"))
                                    .size(theme::TINY)
                                    .color(MUTED),
                            )
                            .truncate()
                            .halign(Align::Min),
                        );
                    } else if ui
                        .link(
                            RichText::new(t().center.status_set_up_server)
                                .size(theme::TINY)
                                .color(BLUE),
                        )
                        .clicked()
                    {
                        self.server_dialog = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .size(theme::TINY)
                                .color(MUTED),
                        );
                        if host.running || host.starting {
                            let connected = lock_shared(&self.shared)
                                .host_handle
                                .as_ref()
                                .is_some_and(|h| h.status().connected);
                            let text = if connected {
                                t().center.being_controlled
                            } else if host.starting {
                                tr("正在启动…", "Starting…")
                            } else {
                                tr("本机被控运行中", "Host active")
                            };
                            ui.add_space(24.0);
                            ui.label(RichText::new(text).size(theme::TINY).color(GREEN))
                                .on_hover_text(tr(host.presence_label.0, host.presence_label.1));
                            dot(ui, GREEN);
                        }
                    });
                });
            });
        let rect = panel.response.rect;
        ui.painter()
            .hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, LINE));
    }

    fn navigation(&mut self, ui: &mut egui::Ui, host: &HostRuntimeState) {
        let panel = egui::Panel::left("center-navigation")
            .resizable(false)
            .exact_size(theme::SIDEBAR_WIDTH)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 20,
                // The account footer keeps its own space above the status bar.
                bottom: 0,
            }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                let logo = crate::ui::branding::logo_size(theme::LOGO_SIDEBAR);
                crate::ui::branding::paint_logo(
                    ui.painter(),
                    row.center().x - logo.x * 0.5,
                    row.center().y,
                    theme::LOGO_SIDEBAR,
                    TEXT,
                );
                ui.add_space(24.0);
                for (page, icon) in [
                    (Page::Devices, Icon::Monitor),
                    (Page::ThisDevice, Icon::Host),
                    (Page::Records, Icon::Records),
                    (Page::Notices, Icon::Notices),
                    (Page::Settings, Icon::Settings),
                ] {
                    if page == Page::Settings {
                        ui.add_space(14.0);
                        ui.separator();
                        ui.add_space(8.0);
                    }
                    let locked = match page {
                        Page::Notices => self.account.is_none(),
                        Page::Records => self.server_config.is_none(),
                        _ => false,
                    };
                    let count = match page {
                        Page::ThisDevice if host.running => Some(1),
                        Page::Devices if self.account.is_some() => {
                            Some(lock_shared(&self.shared).server_devices.len())
                        }
                        _ => None,
                    };
                    if nav_item(ui, icon, page.title(), count, locked, self.page == page) {
                        self.page = page;
                        self.confirm_power = None;
                        self.show_code = false;
                        self.custom_code.clear();
                        self.idle_host = None;
                        self.refresh_local_snapshots();
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(Align::Min), |ui| {
                    self.account_footer(ui)
                });
            });
        ui.painter().vline(
            panel.response.rect.right() - 0.5,
            panel.response.rect.y_range(),
            Stroke::new(1.0, LINE),
        );
    }

    fn account_footer(&mut self, ui: &mut egui::Ui) {
        let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
        let bounds = bounds.shrink2(vec2(6.0, 0.0));
        ui.painter()
            .hline(bounds.x_range(), bounds.top(), Stroke::new(1.0, LINE));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bounds)
                .layout(egui::Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().interact_size.y = 28.0;
                if self.account.is_some() {
                    if glyph(ui, Icon::Logout, t().common.sign_out, MUTED)
                        .on_hover_text(t().common.sign_out)
                        .clicked()
                    {
                        self.logout();
                    }
                } else if ui
                    .add(primary(t().common.sign_in).min_size(vec2(64.0, 28.0)))
                    .clicked()
                {
                    self.server_dialog = true;
                }
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    let name = self
                        .account
                        .as_ref()
                        .map_or(t().common.signed_out, |(_, name)| name.as_str());
                    ui.add(egui::Label::new(name).truncate())
                        .on_hover_text(name);
                });
            },
        );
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
        let mut full_output = ctx.run_ui(raw_input, |ui| {
            if let Some(viewer) = self.viewer.as_mut() {
                viewer_action = viewer.draw_ui(ui, &win, true, video_frame.as_ref());
            } else {
                self.draw_launcher_ui(ui);
            }
        });

        egui_state.handle_platform_output(&win, full_output.platform_output);
        let primitives = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        presenter.apply_textures_delta(&full_output.textures_delta);
        let top_inset_px = self.viewer.as_ref().map_or(0.0, ActiveViewer::top_inset_px);
        presenter.render(video_frame.as_ref(), &primitives, top_inset_px);
        presenter.free_textures(&full_output.textures_delta.free);
        full_output.textures_delta.clear();

        if let Some(viewer) = self.viewer.as_mut() {
            viewer.sync_cursor(&win);
        }

        self.presenter = Some(presenter);
        self.egui_state = Some(egui_state);

        match viewer_action {
            ViewerAction::Disconnect => self.stop_viewer_and_return(),
            ViewerAction::Retry => {
                if let Some(viewer) = &self.viewer {
                    self.start_viewer(viewer.target().clone());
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
            .with_title((t().app.window_title)(crate::APP_NAME))
            .with_inner_size(LogicalSize::new(1180.0, 760.0))
            .with_min_inner_size(CONTROL_CENTER_MIN);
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
        self.webview = unsafe { MacWebView::attach(ns_view, self.proxy.clone()) };
        if self.webview.is_none() {
            win.request_redraw();
        }
        self.window = Some(win);
        self.tray = MacTray::new(self.proxy.clone());
        self.sync_tray();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ViewerEvent) {
        let saved = lock_shared(&self.shared).saved_server.take();
        if let Some(config) = saved {
            self.sync_account(Some(config));
        }
        if let ViewerEvent::Popout(id) = event {
            if let Some(viewer) = &self.viewer {
                viewer.redraw_popout(id);
            }
            return;
        }
        if self.host_cancel.is_some() {
            let stopped = {
                let shared = lock_shared(&self.shared);
                !shared.host.running && !shared.host.starting
            };
            if stopped {
                self.host_cancel = None;
                self.sync_tray();
            }
        }
        while let Some(action) = self.tray.as_ref().and_then(MacTray::next) {
            match action {
                TrayAction::ShowWindow => self.show_window(),
                TrayAction::ConnectRecent(index) => {
                    self.show_window();
                    if let Some(key) = self.tray_keys.get(index).cloned() {
                        self.connect_recent(&key);
                    }
                }
                TrayAction::ToggleHost if self.host_cancel.is_some() => self.stop_local_host(),
                TrayAction::ToggleHost => self.start_local_host(),
                TrayAction::Quit => return self.quit(event_loop),
            }
        }
        if self.viewer.is_some() {
            self.update_record(false);
        } else {
            self.sync_account(self.server_config.clone());
            self.process_webview();
        }
        if self.viewer.is_some() || self.webview.is_none() {
            if let Some(win) = &self.window {
                win.request_redraw();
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
            WindowEvent::Focused(true) if self.viewer.is_none() => {
                self.tcc_perms = tcc::preflight();
                self.push_webview_state();
            }
            WindowEvent::CloseRequested => {
                if !self.force_quit && self.tray.is_some()
                    && (self.prefs.minimize_to_tray || self.host_cancel.is_some())
                {
                    if self.viewer.is_some() {
                        self.stop_viewer_and_return();
                    }
                    self.prefs.save();
                    if let Some(win) = &self.window {
                        win.set_visible(false);
                    }
                } else {
                    self.quit(event_loop);
                }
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
                if self.viewer.is_some() || self.webview.is_none() {
                    self.render_frame();
                }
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
            viewer.update_popouts(event_loop);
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
            let busy = {
                let state = lock_shared(&self.shared);
                state.lan_scanning
                    || state.server_busy
                    || state.server_devices_loading
                    || state.host.starting
                    || state.diag_running
            };
            let refresh = Duration::from_millis(if busy { 120 } else { 500 });
            if self.last_refresh.elapsed() >= refresh {
                self.last_refresh = Instant::now();
                if self.webview.is_some() {
                    self.process_webview();
                } else if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + refresh.min(Duration::from_millis(100)),
            ));
        }
    }
}

fn open_macos_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

fn build_hardware_diag_report() -> String {
    let mut out = String::new();
    match device_profile::Hardware::read() {
        Ok(hw) => {
            out.push_str(&format!(
                "{} ({})\nOS: {}\nCPU: {} · RAM: {} MiB\n",
                hw.name, hw.base_board, hw.os, hw.cpu, hw.memory
            ));
        }
        Err(err) => out.push_str(&format!("{} {err:#}\n", tr("硬件读取失败", "Hardware probe failed"))),
    }
    let perms = tcc::preflight();
    out.push_str(&format!(
        "TCC ：screen_recording={} accessibility={}\n",
        perms.screen_recording, perms.accessibility
    ));
    if let Ok(screens) = super::display::active_screens() {
        for s in screens {
            out.push_str(&format!(
                "{} [{}] {} {}x{}@{}Hz primary={}\n", tr("屏幕", "Display"),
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
            Ok((hw, None)) => out.push_str(&format!("VT {label:<5}: hw={hw} {}\n", tr("无输出", "No output"))),
            Err(err) => out.push_str(&format!("VT {label:<5}: {err:#}\n")),
        }
    }
    out
}

/// Launch the native macOS Farwing Control Center GUI (must run on the macOS main thread).
pub fn run_gui_window() -> Result<()> {
    crate::i18n::init();
    let _logging = crate::diagnostics::logging::init(None, None)
        .inspect_err(|err| eprintln!("Farwing logging: {err:#}"));
    let rt = Arc::new(
        tokio::runtime::Runtime::new().context("failed to create Tokio runtime for macOS GUI")?,
    );
    let event_loop = EventLoop::<ViewerEvent>::with_user_event()
        .build()
        .context("failed to create macOS GUI EventLoop")?;
    let proxy = event_loop.create_proxy();

    let mut app = MacGuiApp::new(rt, proxy);
    let run_result = event_loop.run_app(&mut app);
    if app.viewer.is_some() {
        app.update_record(true);
    }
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
        let legacy: GuiPrefs = serde_json::from_str(r#"{"host_port":"28891"}"#).unwrap();
        assert!(legacy.minimize_to_tray && legacy.default_swap_cmd_ctrl);
        assert!(!legacy.default_relative_mouse && !legacy.default_invert_scroll);
        assert_eq!(legacy.default_codec, "auto");
        assert_eq!(legacy.default_quality, "auto");
        let prefs = GuiPrefs {
            direct_address: "203.0.113.10:28890".to_owned(),
            auth_mode: DirectAuthMode::Key,
            host_serverless: false,
            host_port: "28891".to_owned(),
            service_serverless: true,
            service_port: "28890".to_owned(),
            default_codec: "h265".into(),
            default_quality: "original".into(),
            default_relative_mouse: true,
            default_swap_cmd_ctrl: false,
            ..GuiPrefs::default()
        };
        let encoded = serde_json::to_string(&prefs).expect("serialize GuiPrefs");
        let decoded: GuiPrefs = serde_json::from_str(&encoded).expect("deserialize GuiPrefs");
        assert_eq!(decoded.direct_address, "203.0.113.10:28890");
        assert_eq!(decoded.auth_mode, DirectAuthMode::Key);
        assert!(!decoded.host_serverless);
        assert_eq!(decoded.host_port, "28891");
        assert_eq!(decoded, prefs);
        let defaults = decoded.viewer_defaults();
        assert!(defaults.relative_mouse && !defaults.swap_cmd_ctrl);
        assert_eq!(defaults.codec, crate::media::CodecPreference::PreferH265);
        assert_eq!(defaults.quality, crate::features::stream_control::StreamQuality::Original);
    }

    #[test]
    fn gui_renders_all_tabs_into_nonempty_meshes() {
        let ctx = egui::Context::default();
        assert!(install_macos_fonts(&ctx));

        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(1080.0, 720.0),
        ));
        for tab in [
            Page::Devices,
            Page::ThisDevice,
            Page::Records,
            Page::Notices,
            Page::Settings,
        ] {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    cards::page_header(ui, tab.title(), "", |_| {});
                    cards::locked(
                        ui,
                        t().center.status_no_server,
                        None,
                        false,
                        &[t().center.status_set_up_server],
                    );
                });
            });
            let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
            assert!(
                !primitives.is_empty(),
                "expected tessellated UI meshes for tab {tab:?}"
            );
            out.textures_delta.clear();
        }
    }
}
