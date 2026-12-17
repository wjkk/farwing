//! JSON IPC contract between the macOS `WKWebView` Control Center frontend
//! and [`MacGuiApp`].

use super::super::unlock;
use super::*;
use crate::account::api::device_id_text;
use crate::account::power::PowerAction;
use crate::diagnostics::{bundle, logging};
use crate::features::host::assist::{Mode, Passwords, Rotation, Settings};
use crate::transport::direct::store;
use farwing_protocol::api::RecordOutcome;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::Stdio;
use std::sync::mpsc::TryRecvError;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebState {
    version: &'static str,
    arch: &'static str,
    lang: &'static str,
    effective_lang: &'static str,
    toast: Option<WebToast>,
    server: WebServerState,
    account: Option<WebAccount>,
    server_devices: Vec<WebServerDevice>,
    shared_devices: Vec<WebServerDevice>,
    lan: WebLanState,
    recents: Vec<WebRecent>,
    local_device: Option<WebLocalDevice>,
    host: WebHostState,
    trusted: Vec<WebTrusted>,
    tcc: WebTccState,
    service: WebServiceState,
    records: WebRecordsState,
    prefs: WebPrefs,
    diag: WebDiagState,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebToast {
    message: String,
    is_error: bool,
    age_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebServerState {
    configured: bool,
    origin: String,
    fingerprint: String,
    busy: bool,
    probe_output: Option<String>,
    probe_sha256: Option<String>,
    devices_loading: bool,
    devices_error: Option<String>,
    power_busy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebAccount {
    user_id: String,
    username: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebServerDevice {
    device_id: String,
    formatted_id: String,
    alias: String,
    platform: String,
    platform_label: String,
    online: bool,
    status_label: String,
    version_name: String,
    support_wol: bool,
    capabilities: Vec<String>,
    granted: Vec<String>,
    shared: bool,
    has_unlock: bool,
    unlock_auto: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLanState {
    scanning: bool,
    error: Option<String>,
    hosts: Vec<WebLanHost>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLanHost {
    name: String,
    device_id: String,
    formatted_id: String,
    address: String,
    platform: String,
    platform_label: String,
    has_unlock: bool,
    unlock_auto: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebRecent {
    key: String,
    address: String,
    host_name: String,
    remark: String,
    device_id: String,
    formatted_id: String,
    platform: String,
    pinned: bool,
    favorite: bool,
    trusted: bool,
    last_connected: i64,
    last_connected_label: String,
    wol_mac: String,
    wol_ip: String,
    wol_prefix: u8,
    unlock_key: String,
    has_unlock: bool,
    unlock_auto: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLocalDevice {
    name: String,
    device_id: String,
    formatted_id: String,
    public_key: String,
    local_ips: Vec<String>,
    direct_port: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebHostState {
    running: bool,
    starting: bool,
    connected: bool,
    mode_label: String,
    listening_port: Option<u16>,
    codecs_label: String,
    presence_label: String,
    last_error: Option<String>,
    serverless: bool,
    host_port: String,
    access: Option<WebAccessState>,
    pending_request: Option<WebPendingRequest>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebAccessState {
    enabled: bool,
    saving: bool,
    mode: &'static str,
    passwords: &'static str,
    rotation: &'static str,
    code: String,
    has_custom_code: bool,
    connect_id: String,
    share_text: String,
    grants: Vec<String>,
    offered_caps: Vec<WebCapOption>,
    save_error: Option<String>,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebCapOption {
    id: &'static str,
    label: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebPendingRequest {
    id: String,
    token: String,
    name: String,
    device_id: String,
    formatted_id: String,
    pairing: Option<String>,
    control: bool,
    responding: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebTrusted {
    device_id: String,
    formatted_id: String,
    name: String,
    public_key: String,
    grants: Vec<String>,
    paired: bool,
    trusted_since: String,
    last_seen: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebTccState {
    screen_recording: bool,
    accessibility: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebServiceState {
    installed: bool,
    loaded: bool,
    running: bool,
    pid: Option<u32>,
    label: String,
    plist_path: String,
    state: String,
    serverless: bool,
    port: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebRecordsState {
    loading: bool,
    error: Option<String>,
    local: Vec<WebLocalRecord>,
    server_connections: Vec<WebServerConnectionRecord>,
    server_events: Vec<WebAccountEvent>,
    more_connections: bool,
    more_events: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLocalRecord {
    timestamp: i64,
    ended_at: i64,
    when: String,
    duration: String,
    target_key: String,
    target_label: String,
    device_id: String,
    platform: String,
    host_name: String,
    mode: String,
    mode_label: String,
    auth_mode: String,
    auth_label: String,
    outcome: String,
    outcome_kind: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebRecordFile {
    name: String,
    count: u32,
    bytes: String,
    upload: bool,
    outcome: String,
    ok: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebServerConnectionRecord {
    id: i64,
    started_at: i64,
    ended_at: i64,
    controller: String,
    controller_device_id: String,
    controller_platform: String,
    host_name: String,
    host_device_id: String,
    host_platform: String,
    is_incoming: bool,
    when: String,
    time_range: String,
    duration: String,
    outcome: String,
    outcome_kind: &'static str,
    end_reason: String,
    meta: String,
    direct: bool,
    path: String,
    source: String,
    bytes: String,
    picture: String,
    rtt_ms: u32,
    stalls: u32,
    reconnects: u32,
    control_label: String,
    camera: bool,
    files: Vec<WebRecordFile>,
    more_files: u32,
    ports: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebAccountEvent {
    id: i64,
    at: i64,
    kind_label: String,
    when: String,
    detail: String,
    actor: String,
    ip: String,
    ok: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebPrefs {
    direct_address: String,
    auth_mode: &'static str,
    minimize_to_tray: bool,
    swap_cmd_ctrl: bool,
    invert_scroll: bool,
    relative_mouse: bool,
    default_codec: String,
    default_quality: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebDiagState {
    running: bool,
    output: Option<String>,
    exporting: bool,
    export_progress: f32,
    export_stage: String,
    export_path: Option<String>,
    export_error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum WebCommand {
    Refresh,
    DismissToast,
    SetLanguage {
        choice: String,
    },
    QuickConnect {
        address: String,
        #[serde(default)]
        code: String,
        #[serde(default)]
        ask: bool,
    },
    ConnectServerDevice {
        #[serde(rename = "deviceId")]
        device_id: String,
    },
    ConnectLan {
        address: String,
        #[serde(rename = "deviceId")]
        device_id: String,
        #[serde(default)]
        code: String,
        #[serde(default)]
        ask: bool,
    },
    ConnectRecent {
        key: String,
    },
    ScanLan,
    RefreshServerDevices,
    UpdateRecent {
        key: String,
        pinned: Option<bool>,
        favorite: Option<bool>,
        remark: Option<String>,
        #[serde(rename = "wolMac")]
        wol_mac: Option<String>,
        #[serde(rename = "wolIp")]
        wol_ip: Option<String>,
        #[serde(rename = "wolPrefix")]
        wol_prefix: Option<u8>,
    },
    RemoveRecent {
        key: String,
    },
    WakeRecent {
        key: String,
    },
    PowerServerDevice {
        #[serde(rename = "deviceId")]
        device_id: String,
        action: String,
    },
    SaveUnlockPassword {
        #[serde(rename = "targetKey")]
        target_key: String,
        password: String,
        #[serde(rename = "autoUnlock")]
        auto_unlock: bool,
    },
    ClearUnlockPassword {
        #[serde(rename = "targetKey")]
        target_key: String,
    },
    ToggleHost {
        enable: bool,
    },
    SetHostConfig {
        serverless: bool,
        port: String,
    },
    AnswerHostRequest {
        id: String,
        token: String,
        allow: bool,
    },
    UpdateAccess {
        enabled: Option<bool>,
        mode: Option<String>,
        passwords: Option<String>,
        rotation: Option<String>,
        #[serde(rename = "customCode")]
        custom_code: Option<String>,
        grants: Option<Vec<String>>,
        #[serde(rename = "refreshCode")]
        refresh_code: Option<bool>,
        retry: Option<bool>,
    },
    AddTrusted {
        #[serde(rename = "deviceId")]
        device_id: String,
        #[serde(rename = "publicKey")]
        public_key: String,
        name: String,
    },
    UpdateTrustedGrants {
        #[serde(rename = "deviceId")]
        device_id: String,
        grants: Vec<String>,
    },
    RemoveTrusted {
        #[serde(rename = "deviceId")]
        device_id: String,
    },
    RequestPermission {
        screen: bool,
    },
    OpenPermissionSettings {
        screen: bool,
    },
    RefreshPermissions,
    ServiceAction {
        action: String,
        serverless: Option<bool>,
        port: Option<String>,
    },
    ProbeServer {
        address: String,
    },
    SaveServer {
        address: String,
        #[serde(default)]
        fingerprint: String,
        #[serde(rename = "signIn", default)]
        sign_in: bool,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    ClearServer,
    Logout,
    LoadRecords {
        tab: String,
        #[serde(default)]
        more: bool,
        #[serde(default)]
        refresh: bool,
    },
    ClearLocalRecords,
    RemoveLocalRecord {
        timestamp: i64,
        #[serde(rename = "targetLabel")]
        target_label: String,
    },
    ReconnectLocalRecord {
        #[serde(rename = "targetKey", default)]
        target_key: String,
        #[serde(rename = "targetLabel", default)]
        target_label: String,
        #[serde(rename = "deviceId", default)]
        device_id: String,
    },
    UpdatePrefs {
        #[serde(rename = "minimizeToTray")]
        minimize_to_tray: Option<bool>,
        #[serde(rename = "swapCmdCtrl")]
        swap_cmd_ctrl: Option<bool>,
        #[serde(rename = "invertScroll")]
        invert_scroll: Option<bool>,
        #[serde(rename = "relativeMouse")]
        relative_mouse: Option<bool>,
        #[serde(rename = "defaultCodec")]
        default_codec: Option<String>,
        #[serde(rename = "defaultQuality")]
        default_quality: Option<String>,
    },
    RunHardwareDiag,
    ExportDiagnostics,
    RevealPath {
        path: String,
    },
    OpenLogFolder,
    CheckUpdates,
    CopyText {
        text: String,
        label: Option<String>,
    },
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Password => "password",
        Mode::Confirmation => "confirmation",
        Mode::PasswordConfirmation => "password_confirmation",
    }
}

fn parse_mode(s: &str) -> Option<Mode> {
    match s {
        "password" | "code" => Some(Mode::Password),
        "confirmation" | "ask" => Some(Mode::Confirmation),
        "password_confirmation" | "code_or_ask" => Some(Mode::PasswordConfirmation),
        _ => None,
    }
}

fn passwords_str(p: Passwords) -> &'static str {
    match p {
        Passwords::Random => "random",
        Passwords::Custom => "custom",
        Passwords::Both => "both",
    }
}

fn parse_passwords(s: &str) -> Option<Passwords> {
    match s {
        "random" | "temporary" => Some(Passwords::Random),
        "custom" => Some(Passwords::Custom),
        "both" => Some(Passwords::Both),
        _ => None,
    }
}

fn rotation_str(r: Rotation) -> &'static str {
    match r {
        Rotation::AfterVisit => "after-visit",
        Rotation::Hours(6) => "6h",
        Rotation::Hours(24) => "1d",
        Rotation::Hours(168) => "7d",
        Rotation::Never => "never",
        Rotation::Hours(_) => "1d",
    }
}

fn parse_rotation(s: &str) -> Option<Rotation> {
    Rotation::parse(s).ok()
}

fn copy_to_macos_clipboard(text: &str) -> bool {
    let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn unlock_status_for(key: &str) -> (bool, bool) {
    if key.is_empty() {
        return (false, true);
    }
    match unlock::load(key).ok().flatten() {
        Some(cred) => (true, cred.auto_unlock),
        None => (false, true),
    }
}

impl MacGuiApp {
    pub(super) fn process_webview(&mut self) {
        let messages = match &self.webview {
            Some(wv) => wv.drain_messages(),
            None => return,
        };
        for raw in messages {
            match serde_json::from_str::<WebCommand>(&raw) {
                Ok(cmd) => self.handle_web_command(cmd),
                Err(error) => {
                    tracing::warn!(%error, raw, "ignored malformed webview command");
                }
            }
        }
        // Poll async records & diagnostic export when WebView is active.
        if self.viewer.is_none() {
            self.poll_webview_background_tasks();
            self.push_webview_state();
        }
    }

    fn poll_webview_background_tasks(&mut self) {
        if let Some(rx) = &self.history.pending {
            match rx.try_recv() {
                Ok(result) => self.finish_records(result),
                Err(TryRecvError::Disconnected) => {
                    self.finish_records(Err(t().app.request_send_failed.into()))
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(task) = &self.export {
            match task.receiver.try_recv() {
                Ok(result) => {
                    self.export = None;
                    self.export_result = Some(result.map(|saved| saved.path.clone()));
                }
                Err(TryRecvError::Disconnected) => {
                    self.export = None;
                    self.export_result = Some(Err(crate::i18n::t().session.diag_export_crashed.into()));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(host) = lock_shared(&self.shared).host_handle.clone() {
            host.assistance.touch_ui();
        }
    }

    pub(super) fn push_webview_state(&mut self) {
        let can_push = self
            .webview
            .as_ref()
            .is_some_and(|wv| wv.is_ready() && wv.is_visible());
        if !can_push {
            return;
        }
        let state = self.build_web_state();
        if let Ok(json) = serde_json::to_string(&state)
            && let Some(wv) = self.webview.as_mut()
        {
            wv.push_state_json(&json);
        }
    }

    fn build_web_state(&mut self) -> WebState {
        let (
            toast,
            lan_scanning,
            lan_error,
            lan_hosts,
            server_devices_loading,
            server_devices,
            server_shared,
            server_devices_error,
            server_busy,
            power_busy,
            probe_output,
            probe_sha256,
            diag_running,
            diag_output,
            host_state,
            active_host_handle,
        ) = {
            let s = lock_shared(&self.shared);
            (
                s.toast
                    .as_ref()
                    .filter(|(_, _, at)| at.elapsed() < Duration::from_secs(6))
                    .map(|(msg, err, at)| WebToast {
                        message: msg.clone(),
                        is_error: *err,
                        age_ms: at.elapsed().as_millis() as u64,
                    }),
                s.lan_scanning,
                s.lan_error.clone(),
                s.lan_hosts.clone(),
                s.server_devices_loading,
                s.server_devices.clone(),
                s.server_shared.clone(),
                s.server_devices_error.clone(),
                s.server_busy,
                s.power_busy,
                s.server_probe_output.clone(),
                s.server_probe_sha256.clone(),
                s.diag_running,
                s.diag_output.clone(),
                s.host.clone(),
                s.host_handle.clone(),
            )
        };

        let host_connected = active_host_handle
            .as_ref()
            .is_some_and(|h| h.status().connected);
        let pending_request = active_host_handle.as_ref().and_then(|h| {
            h.assistance.snapshot().pending.map(|req| WebPendingRequest {
                id: req.id,
                token: req.token,
                name: req.name,
                formatted_id: device_id_text(&req.device_id),
                device_id: req.device_id,
                pairing: req.pairing,
                control: req.control,
                responding: req.responding,
            })
        });

        let access = self.host_handle().map(|handle| {
            let snap = handle.assistance.snapshot();
            let host_status = handle.status();
            let settings = &snap.settings;
            let code = if settings.passwords == Passwords::Custom {
                settings.custom_code.clone()
            } else {
                settings.code.clone()
            };
            let local_id = self
                .local_device
                .as_ref()
                .map(|d| d.identity.device_id.as_str())
                .unwrap_or_default();
            let server_origin = self.server_config.as_ref().map(|s| s.origin());
            let share = gui_host::share_text(local_id, &snap.connect_id, settings, server_origin);
            let offered_caps = Settings::OFFERED
                .iter()
                .map(|&cap| WebCapOption {
                    id: cap,
                    label: crate::i18n::cap_label(cap),
                })
                .collect();
            WebAccessState {
                enabled: settings.enabled,
                saving: host_status.saving,
                mode: mode_str(settings.mode),
                passwords: passwords_str(settings.passwords),
                rotation: rotation_str(settings.rotation),
                code,
                has_custom_code: !settings.custom_code.is_empty(),
                connect_id: snap.connect_id,
                share_text: share,
                grants: settings.grants(),
                offered_caps,
                save_error: host_status.settings_error,
                error: snap.error,
            }
        });

        let map_server_device = |dev: &DeviceInfo| {
            let unlock_key = unlock::device_key(&dev.device_id).unwrap_or_default();
            let (has_unlock, unlock_auto) = unlock_status_for(&unlock_key);
            WebServerDevice {
                device_id: dev.device_id.clone(),
                formatted_id: device_id_text(&dev.device_id),
                alias: dev.alias.clone(),
                platform: dev.platform.as_str().to_owned(),
                platform_label: dev.platform_label().to_owned(),
                online: dev.is_connected(),
                status_label: dev.status_label().to_owned(),
                version_name: dev.version_name.clone(),
                support_wol: dev.support_wol,
                capabilities: dev.capabilities.clone(),
                granted: dev.granted.clone(),
                shared: dev.is_shared(),
                has_unlock,
                unlock_auto,
            }
        };

        let lan_items = lan_hosts
            .iter()
            .map(|h| {
                let addr = h.target().to_string();
                let ukey = unlock::direct_target_key(&addr).unwrap_or_default();
                let (has_unlock, unlock_auto) = unlock_status_for(&ukey);
                WebLanHost {
                    name: h.announce.name.clone(),
                    formatted_id: device_id_text(&h.announce.device_id),
                    device_id: h.announce.device_id.clone(),
                    address: addr,
                    platform: h.announce.platform.as_str().to_owned(),
                    platform_label: h.announce.platform.as_str().to_owned(),
                    has_unlock,
                    unlock_auto,
                }
            })
            .collect();

        let recents_items = self
            .recents
            .sorted()
            .into_iter()
            .filter_map(|key| {
                let meta = self.recents.0.get(&key)?;
                let addr = gui_devices::address(&key).to_owned();
                let unlock_key = if !meta.device_id.is_empty() {
                    unlock::device_key(&meta.device_id).unwrap_or_default()
                } else {
                    unlock::direct_target_key(&addr).unwrap_or_default()
                };
                let (has_unlock, unlock_auto) = unlock_status_for(&unlock_key);
                Some(WebRecent {
                    key: key.clone(),
                    address: addr,
                    host_name: meta.host_name.clone(),
                    remark: meta.remark.clone(),
                    formatted_id: if meta.device_id.is_empty() {
                        String::new()
                    } else {
                        device_id_text(&meta.device_id)
                    },
                    device_id: meta.device_id.clone(),
                    platform: meta.platform.clone(),
                    pinned: meta.pinned,
                    favorite: meta.favorite,
                    trusted: meta.trusted,
                    last_connected: meta.last_connected,
                    last_connected_label: if meta.last_connected > 0 {
                        cards::when(meta.last_connected)
                    } else {
                        String::new()
                    },
                    wol_mac: meta.wol_mac.clone(),
                    wol_ip: meta.wol_ip.clone(),
                    wol_prefix: meta.wol_prefix,
                    unlock_key,
                    has_unlock,
                    unlock_auto,
                })
            })
            .collect();

        let local_device = self.local_device.as_ref().map(|d| WebLocalDevice {
            name: d.name.clone(),
            formatted_id: device_id_text(&d.identity.device_id),
            device_id: d.identity.device_id.clone(),
            public_key: d.identity.public_key().to_owned(),
            local_ips: self.local_ips.clone(),
            direct_port: self.prefs.host_port.clone(),
        });

        let trusted = self
            .trusted_devices
            .iter()
            .map(|dev| WebTrusted {
                formatted_id: device_id_text(&dev.device_id),
                device_id: dev.device_id.clone(),
                name: dev.name.clone(),
                public_key: dev.public_key.clone(),
                grants: dev.grants.clone(),
                paired: dev.paired,
                trusted_since: cards::when(dev.trusted_at),
                last_seen: if dev.last_seen > 0 {
                    cards::when(dev.last_seen)
                } else {
                    t().center.never.into()
                },
            })
            .collect();

        let svc_installed = self.service_status.as_ref().is_some_and(|s| s.installed);
        let svc_loaded = self.service_status.as_ref().is_some_and(|s| s.loaded);
        let svc_running = self
            .service_status
            .as_ref()
            .is_some_and(|s| s.loaded && s.pid.is_some());
        let service_state = WebServiceState {
            installed: svc_installed,
            loaded: svc_loaded,
            running: svc_running,
            pid: self.service_status.as_ref().and_then(|s| s.pid),
            label: self
                .service_status
                .as_ref()
                .map(|s| s.label.clone())
                .unwrap_or_default(),
            plist_path: self
                .service_status
                .as_ref()
                .map(|s| s.plist_path.display().to_string())
                .unwrap_or_default(),
            state: if !svc_installed {
                tr("未安装", "Not installed").to_owned()
            } else {
                self.service_status
                    .as_ref()
                    .and_then(|s| s.state.clone())
                    .unwrap_or_else(|| "stopped".to_owned())
            },
            serverless: self.prefs.service_serverless,
            port: self.prefs.service_port.clone(),
        };

        let local_device_id = self
            .local_device
            .as_ref()
            .map(|d| d.identity.device_id.as_str())
            .unwrap_or_default();

        let local_records = self
            .records
            .0
            .iter()
            .take(100)
            .map(|rec| {
                let mode_label = match rec.mode.as_str() {
                    "server" => tr("云端 / 中继", "Cloud / Relay"),
                    "direct" => tr("直连", "Direct"),
                    other => other,
                }
                .to_owned();
                let auth_label = match rec.auth_mode.as_str() {
                    "account" => tr("账号免密", "Account"),
                    "key" => tr("受信任设备", "Trusted Key"),
                    "code" => tr("访问码", "Access Code"),
                    "ask" => tr("本机确认", "Approval"),
                    other => other,
                }
                .to_owned();
                let duration = if rec.ended_at > rec.timestamp {
                    gui_records::duration(rec.ended_at - rec.timestamp)
                } else {
                    String::new()
                };
                let (outcome, outcome_kind) = match rec.outcome.as_str() {
                    "ended" => (
                        if duration.is_empty() {
                            tr("已结束", "Ended").to_owned()
                        } else {
                            duration.clone()
                        },
                        "ok",
                    ),
                    "connected" => (tr("已连接", "Connected").to_owned(), "ok"),
                    "launched" => (tr("连接中", "Connecting").to_owned(), "open"),
                    "cancelled" => (tr("已取消", "Cancelled").to_owned(), "warn"),
                    "failed" => (tr("连接失败", "Failed").to_owned(), "error"),
                    other => (other.to_owned(), "ok"),
                };
                WebLocalRecord {
                    timestamp: rec.timestamp,
                    ended_at: rec.ended_at,
                    when: cards::when(rec.timestamp),
                    duration,
                    target_key: rec.target_key.clone(),
                    target_label: rec.target_label.clone(),
                    device_id: rec.device_id.clone(),
                    platform: rec.platform.clone(),
                    host_name: rec.host_name.clone(),
                    mode: rec.mode.clone(),
                    mode_label,
                    auth_mode: rec.auth_mode.clone(),
                    auth_label,
                    outcome,
                    outcome_kind,
                }
            })
            .collect();

        let rec_text = &t().records;
        let server_connections = self
            .history
            .connections
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|r| {
                        let route = r.viewer.as_ref().map_or("", |v| (rec_text.route)(&v.route));
                        let relay = r
                            .viewer
                            .as_ref()
                            .map(|v| v.relay.to_uppercase())
                            .unwrap_or_default();
                        let path = gui_records::joined(&[
                            if r.direct { rec_text.direct } else { route },
                            &relay,
                        ]);
                        let meta = gui_records::joined(&[
                            (rec_text.purpose)(&gui_records::wire_name(r.purpose)),
                            (rec_text.relation)(&gui_records::wire_name(r.relation)),
                            (rec_text.admission)(&r.admission),
                            if path.is_empty() {
                                if r.direct { rec_text.direct } else { route }
                            } else {
                                &path
                            },
                        ]);
                        let refused = (rec_text.outcome)(&gui_records::wire_name(r.outcome));
                        let end = r.ended_at.unwrap_or(r.started_at);
                        let duration = gui_records::duration(end - r.started_at);
                        let (outcome, outcome_kind) = if r.outcome == RecordOutcome::Open {
                            (rec_text.open.to_owned(), "open")
                        } else if !refused.is_empty() {
                            (
                                refused.to_owned(),
                                if r.outcome == RecordOutcome::Busy {
                                    "warn"
                                } else {
                                    "error"
                                },
                            )
                        } else {
                            (duration.clone(), "ok")
                        };
                        let mut time_range = cards::when(r.started_at);
                        if end > r.started_at {
                            time_range.push_str(&format!(" – {}", cards::when(end)));
                        }
                        let end_reason = if r.outcome == RecordOutcome::Ended {
                            (rec_text.end_reason)(&r.end_reason).to_owned()
                        } else {
                            String::new()
                        };
                        let source = if !r.ip.is_empty() || !r.direct {
                            let client =
                                if r.controller.platform == farwing_protocol::Platform::Web {
                                    rec_text.web
                                } else {
                                    rec_text.app
                                };
                            gui_records::joined(&[&r.ip, client])
                        } else {
                            String::new()
                        };
                        let rtt_ms = r.viewer.as_ref().map_or(0, |v| v.rtt_ms);
                        let stalls = r.viewer.as_ref().map_or(0, |v| v.stalls);
                        let reconnects = r
                            .viewer
                            .as_ref()
                            .map_or(r.reconnects, |v| v.reconnects.max(r.reconnects));
                        let bytes = r
                            .viewer
                            .as_ref()
                            .filter(|v| v.seconds > 0)
                            .map(|v| {
                                let size = if v.width > 0 {
                                    format!("{}×{}", v.width, v.height)
                                } else {
                                    String::new()
                                };
                                let fps = (rec_text.fps)(&format!("{:.1}", v.fps));
                                let rtt = if v.rtt_ms > 0 {
                                    (rec_text.rtt)(v.rtt_ms)
                                } else {
                                    String::new()
                                };
                                gui_records::joined(&[&size, &fps, &rtt])
                            })
                            .unwrap_or_default();
                        let picture = r
                            .viewer
                            .as_ref()
                            .filter(|v| v.seconds > 0)
                            .map(|v| {
                                let size = if v.width > 0 {
                                    format!("{}×{}", v.width, v.height)
                                } else {
                                    String::new()
                                };
                                let fps = (rec_text.fps)(&format!("{:.1}", v.fps));
                                let rtt = if v.rtt_ms > 0 {
                                    (rec_text.rtt)(v.rtt_ms)
                                } else {
                                    String::new()
                                };
                                let stalls_text = (rec_text.stalls)(v.stalls);
                                let reconn_text = if reconnects > 0 {
                                    (rec_text.reconnects)(reconnects)
                                } else {
                                    String::new()
                                };
                                gui_records::joined(&[
                                    &size,
                                    &fps,
                                    &rtt,
                                    &stalls_text,
                                    &reconn_text,
                                ])
                            })
                            .unwrap_or_default();
                        let (control_label, camera, files, more_files, ports) =
                            if let Some(h) = &r.host_report {
                                let ctrl = if r.purpose == farwing_protocol::api::Purpose::Desktop {
                                    if h.controlled {
                                        rec_text.controlled.to_owned()
                                    } else {
                                        rec_text.view_only.to_owned()
                                    }
                                } else {
                                    String::new()
                                };
                                let files = h
                                    .files
                                    .iter()
                                    .map(|f| WebRecordFile {
                                        name: f.name.clone(),
                                        count: f.count,
                                        bytes: gui_records::bytes(f.bytes),
                                        upload: f.upload,
                                        outcome: (rec_text.file_outcome)(&gui_records::wire_name(
                                            f.outcome,
                                        ))
                                        .to_owned(),
                                        ok: f.outcome == farwing_protocol::api::FileOutcome::Done,
                                    })
                                    .collect();
                                (ctrl, h.camera, files, h.more_files, h.ports.clone())
                            } else {
                                (String::new(), false, Vec::new(), 0, Vec::new())
                            };
                        let is_incoming =
                            !local_device_id.is_empty() && r.host.device_id == local_device_id;
                        WebServerConnectionRecord {
                            id: r.id,
                            started_at: r.started_at,
                            ended_at: end,
                            controller: gui_records::party(&r.controller),
                            controller_device_id: r.controller.device_id.clone(),
                            controller_platform: r.controller.platform.as_str().to_owned(),
                            host_name: if r.host.name.is_empty() {
                                "—".to_owned()
                            } else {
                                r.host.name.clone()
                            },
                            host_device_id: r.host.device_id.clone(),
                            host_platform: r.host.platform.as_str().to_owned(),
                            is_incoming,
                            when: cards::when(r.started_at),
                            time_range,
                            duration,
                            outcome,
                            outcome_kind,
                            end_reason,
                            meta,
                            direct: r.direct,
                            path,
                            source,
                            bytes,
                            picture,
                            rtt_ms,
                            stalls,
                            reconnects,
                            control_label,
                            camera,
                            files,
                            more_files,
                            ports,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let server_events = self
            .history
            .events
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|e| {
                        let kind = (rec_text.event)(&e.kind);
                        WebAccountEvent {
                            id: e.id,
                            at: e.at,
                            kind_label: if kind.is_empty() {
                                e.kind.clone()
                            } else {
                                kind.to_owned()
                            },
                            when: cards::when(e.at),
                            detail: gui_records::event_detail(e),
                            actor: e.actor.clone(),
                            ip: e.ip.clone(),
                            ok: e.ok,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let (exporting, export_progress, export_stage) = if let Some(task) = &self.export {
            let p = task.progress();
            (true, p.fraction(), p.stage.to_owned())
        } else {
            (false, 0.0, String::new())
        };
        let (export_path, export_error) = match &self.export_result {
            Some(Ok(path)) => (Some(path.display().to_string()), None),
            Some(Err(err)) => (None, Some(err.clone())),
            None => (None, None),
        };

        let lang_choice = match self.language {
            crate::i18n::Choice::System => "auto",
            crate::i18n::Choice::ZhCn => "zh",
            crate::i18n::Choice::En => "en",
        };
        let effective_lang = if self.language.language() == crate::i18n::Language::ZhCn {
            "zh"
        } else {
            "en"
        };

        WebState {
            version: env!("CARGO_PKG_VERSION"),
            arch: std::env::consts::ARCH,
            lang: lang_choice,
            effective_lang,
            toast,
            server: WebServerState {
                configured: self.server_config.is_some(),
                origin: self
                    .server_config
                    .as_ref()
                    .map(|s| s.origin().to_owned())
                    .unwrap_or_else(|| self.server_addr_input.clone()),
                fingerprint: self
                    .server_config
                    .as_ref()
                    .and_then(|s| s.pinned_fingerprint().map(|f| f.to_string()))
                    .unwrap_or_else(|| self.server_pin_input.clone()),
                busy: server_busy,
                probe_output,
                probe_sha256,
                devices_loading: server_devices_loading,
                devices_error: server_devices_error,
                power_busy,
            },
            account: self.account.as_ref().map(|(id, name)| WebAccount {
                user_id: id.clone(),
                username: name.clone(),
            }),
            server_devices: server_devices.iter().map(map_server_device).collect(),
            shared_devices: server_shared.iter().map(map_server_device).collect(),
            lan: WebLanState {
                scanning: lan_scanning,
                error: lan_error,
                hosts: lan_items,
            },
            recents: recents_items,
            local_device,
            host: WebHostState {
                running: host_state.running,
                starting: host_state.starting,
                connected: host_connected,
                mode_label: tr(host_state.mode_label.0, host_state.mode_label.1).to_owned(),
                listening_port: host_state.listening_port,
                codecs_label: host_state.codecs_label,
                presence_label: tr(host_state.presence_label.0, host_state.presence_label.1)
                    .to_owned(),
                last_error: host_state.last_error,
                serverless: self.prefs.host_serverless,
                host_port: self.prefs.host_port.clone(),
                access,
                pending_request,
            },
            trusted,
            tcc: WebTccState {
                screen_recording: self.tcc_perms.screen_recording,
                accessibility: self.tcc_perms.accessibility,
            },
            service: service_state,
            records: WebRecordsState {
                loading: self.history.pending.is_some(),
                error: self.history.error.clone(),
                local: local_records,
                server_connections,
                server_events,
                more_connections: self.history.more_connections,
                more_events: self.history.more_events,
            },
            prefs: WebPrefs {
                direct_address: self.prefs.direct_address.clone(),
                auth_mode: match self.prefs.auth_mode {
                    DirectAuthMode::Code => "code",
                    DirectAuthMode::Key => "key",
                    DirectAuthMode::Ask => "ask",
                },
                minimize_to_tray: self.prefs.minimize_to_tray,
                swap_cmd_ctrl: self.prefs.default_swap_cmd_ctrl,
                invert_scroll: self.prefs.default_invert_scroll,
                relative_mouse: self.prefs.default_relative_mouse,
                default_codec: self.prefs.default_codec.clone(),
                default_quality: self.prefs.default_quality.clone(),
            },
            diag: WebDiagState {
                running: diag_running,
                output: diag_output,
                exporting,
                export_progress,
                export_stage,
                export_path,
                export_error,
            },
        }
    }

    fn handle_web_command(&mut self, cmd: WebCommand) {
        match cmd {
            WebCommand::Refresh => {
                self.refresh_local_snapshots();
                if self.account.is_some() {
                    self.refresh_server_devices();
                }
            }
            WebCommand::DismissToast => {
                lock_shared(&self.shared).toast = None;
            }
            WebCommand::SetLanguage { choice } => {
                let next = match choice.as_str() {
                    "zh" => crate::i18n::Choice::ZhCn,
                    "en" => crate::i18n::Choice::En,
                    _ => crate::i18n::Choice::System,
                };
                if next != self.language {
                    self.language = next;
                    self.report_save(crate::i18n::choose(next));
                    if let Some(wv) = self.webview.as_mut() {
                        wv.invalidate_state();
                    }
                }
            }
            WebCommand::QuickConnect { address, code, ask } => {
                let trimmed = address.trim().to_owned();
                if trimmed.is_empty() {
                    return;
                }
                self.prefs.direct_address = trimmed.clone();
                self.access_code = code;
                self.connect_input(&trimmed, ask, None);
            }
            WebCommand::ConnectServerDevice { device_id } => {
                self.start_viewer(ConnectTarget::Server {
                    device_query: device_id,
                });
            }
            WebCommand::ConnectLan {
                address,
                device_id,
                code,
                ask,
            } => {
                self.access_code = code;
                self.connect_input(&address, ask, Some(device_id));
            }
            WebCommand::ConnectRecent { key } => {
                self.connect_recent(&key);
            }
            WebCommand::ScanLan => {
                self.scan_lan();
            }
            WebCommand::RefreshServerDevices => {
                if self.account.is_some() {
                    self.refresh_server_devices();
                }
            }
            WebCommand::UpdateRecent {
                key,
                pinned,
                favorite,
                remark,
                wol_mac,
                wol_ip,
                wol_prefix,
            } => {
                if !self.recents.0.contains_key(&key)
                    && let Some(device_id) = key.strip_prefix("server:")
                {
                    let (host_name, platform) = {
                        let shared = lock_shared(&self.shared);
                        shared
                            .server_devices
                            .iter()
                            .chain(&shared.server_shared)
                            .find(|d| d.device_id == device_id)
                            .map(|d| (d.alias.clone(), d.platform_label().to_owned()))
                            .unwrap_or_default()
                    };
                    self.recents.0.insert(
                        key.clone(),
                        gui_devices::RecentMeta {
                            device_id: device_id.to_owned(),
                            host_name,
                            platform,
                            wol_prefix: 24,
                            ..Default::default()
                        },
                    );
                }
                if let Some(meta) = self.recents.0.get_mut(&key) {
                    if let Some(v) = pinned {
                        meta.pinned = v;
                    }
                    if let Some(v) = favorite {
                        meta.favorite = v;
                    }
                    if let Some(v) = remark {
                        meta.remark = v;
                    }
                    if let Some(v) = wol_mac {
                        meta.wol_mac = v;
                    }
                    if let Some(v) = wol_ip {
                        meta.wol_ip = v;
                    }
                    if let Some(v) = wol_prefix {
                        meta.wol_prefix = v.clamp(1, 30);
                    }
                    self.report_save(self.recents.save());
                    self.sync_tray();
                }
            }
            WebCommand::RemoveRecent { key } => {
                if let Some(meta) = self.recents.0.get(&key) {
                    let id = meta.device_id.clone();
                    if self
                        .known_hosts
                        .iter()
                        .any(|h| h.device_id == id && gui_devices::known_key(h) == key)
                        && let Err(error) = direct::store::forget_host(&id)
                    {
                        self.report_save(Err(error));
                        return;
                    }
                    self.recents.0.remove(&key);
                    self.known_hosts = direct::store::known_hosts();
                    self.report_save(self.recents.save());
                    self.sync_tray();
                }
            }
            WebCommand::WakeRecent { key } => {
                if let Some(meta) = self.recents.0.get(&key) {
                    self.wake_device(meta.wol_mac.clone(), meta.wol_ip.clone(), meta.wol_prefix);
                }
            }
            WebCommand::PowerServerDevice { device_id, action } => {
                let parsed = match action.as_str() {
                    "wake" => Some(PowerAction::Wake),
                    "reboot" => Some(PowerAction::Reboot),
                    "shutdown" => Some(PowerAction::Shutdown),
                    _ => None,
                };
                let dev = {
                    let s = lock_shared(&self.shared);
                    s.server_devices
                        .iter()
                        .find(|d| d.device_id == device_id)
                        .cloned()
                };
                if let (Some(dev), Some(act)) = (dev, parsed) {
                    self.power_device(dev, act);
                }
            }
            WebCommand::SaveUnlockPassword {
                target_key,
                password,
                auto_unlock,
            } => {
                let res = (|| -> Result<()> {
                    let pw = if password.is_empty() {
                        unlock::load(&target_key)?
                            .context(tr("请先输入 Windows 登录密码", "Enter the Windows password"))?
                            .password
                    } else {
                        password
                    };
                    unlock::save(
                        &target_key,
                        &unlock::UnlockCredential {
                            password: pw,
                            auto_unlock,
                        },
                    )
                })();
                match res {
                    Ok(()) => set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("锁屏密码已保存到本机保险库", "Password saved to local vault"),
                        false,
                    ),
                    Err(err) => self.report_save(Err(err)),
                }
            }
            WebCommand::ClearUnlockPassword { target_key } => {
                match unlock::delete(&target_key) {
                    Ok(()) => set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("已清除保存的密码", "Saved password cleared"),
                        false,
                    ),
                    Err(err) => self.report_save(Err(err)),
                }
            }
            WebCommand::ToggleHost { enable } => {
                if enable {
                    self.start_local_host();
                } else {
                    self.stop_local_host();
                }
            }
            WebCommand::SetHostConfig { serverless, port } => {
                self.prefs.host_serverless = serverless;
                self.prefs.host_port = port;
                self.prefs.save();
                self.idle_host = None;
            }
            WebCommand::AnswerHostRequest { id, token, allow } => {
                if let Some(host) = lock_shared(&self.shared).host_handle.clone() {
                    self.report_save(host.assistance.answer(id, token, allow, false));
                }
            }
            WebCommand::UpdateAccess {
                enabled,
                mode,
                passwords,
                rotation,
                custom_code,
                grants,
                refresh_code,
                retry,
            } => {
                if let Some(handle) = self.host_handle() {
                    if retry == Some(true) {
                        self.report_save(handle.assistance.refresh());
                    }
                    let mut settings = handle.assistance.settings();
                    let mut changed = false;
                    if refresh_code == Some(true) {
                        settings.refresh_code();
                        changed = true;
                    }
                    if let Some(v) = enabled {
                        settings.enabled = v;
                        if v && settings.code.is_empty() {
                            settings.refresh_code();
                        }
                        changed = true;
                    }
                    if let Some(m) = mode.as_deref().and_then(parse_mode) {
                        settings.mode = m;
                        changed = true;
                    }
                    if let Some(p) = passwords.as_deref().and_then(parse_passwords) {
                        if !p.custom() || !settings.custom_code.is_empty() || custom_code.is_some() {
                            settings.passwords = p;
                            changed = true;
                        }
                    }
                    if let Some(r) = rotation.as_deref().and_then(parse_rotation) {
                        settings.rotation = r;
                        changed = true;
                    }
                    if let Some(code) = custom_code {
                        if Settings::valid_custom_code(&code) {
                            settings.custom_code = code;
                            settings.passwords = Passwords::Custom;
                            changed = true;
                        } else {
                            set_toast(
                                &self.shared,
                                &self.proxy,
                                tr("自定义访问码需为 8–16 位字母和数字", "Custom code must be 8-16 alphanumeric chars"),
                                true,
                            );
                            return;
                        }
                    }
                    if let Some(list) = grants {
                        settings.grants = Some(farwing_protocol::caps::normalize(&list));
                        changed = true;
                    }
                    if changed {
                        self.save_access(&handle, settings);
                    }
                }
            }
            WebCommand::AddTrusted {
                device_id,
                public_key,
                name,
            } => {
                let id = device_id.split_whitespace().collect::<String>();
                let key = public_key.trim();
                let name = name.trim();
                match direct::store::device_id_of(key) {
                    Some(expected) if expected == id => {
                        let dev = TrustedDevice {
                            device_id: id.clone(),
                            public_key: key.to_owned(),
                            name: if name.is_empty() { id } else { name.to_owned() },
                            grants: vec!["view".into(), "control".into(), "clipboard".into()],
                            trusted_at: chrono::Utc::now().timestamp(),
                            last_seen: 0,
                            paired: false,
                        };
                        match direct::store::save_trusted(dev) {
                            Ok(()) => {
                                self.trusted_devices = direct::store::trusted();
                                set_toast(
                                    &self.shared,
                                    &self.proxy,
                                    tr("已添加受信任主控设备", "Trusted controller added"),
                                    false,
                                );
                            }
                            Err(err) => self.report_save(Err(err)),
                        }
                    }
                    Some(expected) => set_toast(
                        &self.shared,
                        &self.proxy,
                        format!("{} {expected}", tr("公钥对应的设备 ID 应为", "Expected device ID for key")),
                        true,
                    ),
                    None => set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("公钥格式无效（应为 Base64 Ed25519 公钥）", "Expected a Base64 Ed25519 public key"),
                        true,
                    ),
                }
            }
            WebCommand::UpdateTrustedGrants { device_id, grants } => {
                self.report_save(store::set_trusted_grants(&device_id, grants).map(|_| ()));
                self.trusted_devices = store::trusted();
            }
            WebCommand::RemoveTrusted { device_id } => {
                self.report_save(store::remove_trusted(&device_id).map(|_| ()));
                self.trusted_devices = store::trusted();
            }
            WebCommand::RequestPermission { screen } => {
                if screen {
                    tcc::request_screen_recording();
                } else {
                    tcc::request_accessibility();
                }
                self.tcc_perms = tcc::preflight();
            }
            WebCommand::OpenPermissionSettings { screen } => {
                gui_host::permission_settings(screen);
            }
            WebCommand::RefreshPermissions => {
                self.tcc_perms = tcc::preflight();
            }
            WebCommand::ServiceAction {
                action,
                serverless,
                port,
            } => {
                if let Some(v) = serverless {
                    self.prefs.service_serverless = v;
                }
                if let Some(v) = port {
                    self.prefs.service_port = v;
                }
                self.prefs.save();
                let res = match action.as_str() {
                    "install" => service::resolve_binary(None).and_then(|binary| {
                        let port = self.prefs.service_port.trim().parse::<u16>()?;
                        anyhow::ensure!(
                            crate::transport::nat::settings::DIRECT_PORTS.contains(&port),
                            "{}",
                            (t().session.direct_port_range)(1024, 65000)
                        );
                        service::install(&InstallOptions {
                            binary,
                            profile: crate::product::profile().to_owned(),
                            serverless: self.prefs.service_serverless,
                            port: Some(port),
                            no_start: false,
                        })
                    }),
                    "start" => service::start(),
                    "stop" => service::stop().and_then(|_| service::status()),
                    "uninstall" => service::uninstall().and_then(|_| service::status()),
                    _ => service::status(),
                };
                match res {
                    Ok(status) => {
                        self.service_status = Some(status);
                        if action != "refresh" {
                            set_toast(
                                &self.shared,
                                &self.proxy,
                                tr("后台服务已更新", "Background service updated"),
                                false,
                            );
                        }
                    }
                    Err(err) => set_toast(&self.shared, &self.proxy, format!("{err:#}"), true),
                }
            }
            WebCommand::ProbeServer { address } => {
                self.server_addr_input = address;
                self.probe_server();
            }
            WebCommand::SaveServer {
                address,
                fingerprint,
                sign_in,
                username,
                password,
            } => {
                self.server_addr_input = address;
                self.server_pin_input = fingerprint;
                self.login_username = username;
                self.login_password = password;
                self.save_server(sign_in);
            }
            WebCommand::ClearServer => {
                if self.account.is_some() {
                    self.logout();
                }
                match ServerConfig::clear() {
                    Ok(()) => {
                        self.server_addr_input.clear();
                        self.server_pin_input.clear();
                        self.sync_account(None);
                        set_toast(
                            &self.shared,
                            &self.proxy,
                            tr("已清除服务器配置", "Server configuration cleared"),
                            false,
                        );
                    }
                    Err(err) => self.report_save(Err(err)),
                }
            }
            WebCommand::Logout => {
                self.logout();
            }
            WebCommand::LoadRecords { tab, more, refresh } => {
                if self.account.is_none() || self.history.pending.is_some() {
                    return;
                }
                let is_events = tab == "events";
                if refresh {
                    if is_events {
                        self.history.events = None;
                    } else {
                        self.history.connections = None;
                    }
                    self.history.error = None;
                }
                let op = if is_events {
                    let before = if more {
                        self.history
                            .events
                            .as_ref()
                            .and_then(|l| l.last())
                            .map(|e| e.id)
                    } else {
                        None
                    };
                    gui_records::RecordOperation::Events(before)
                } else {
                    let before = if more {
                        self.history
                            .connections
                            .as_ref()
                            .and_then(|l| l.last())
                            .map(|r| r.id)
                    } else {
                        None
                    };
                    gui_records::RecordOperation::Connections(before)
                };
                self.request_records(op);
            }
            WebCommand::ClearLocalRecords => {
                self.records.0.clear();
                self.report_save(self.records.save());
            }
            WebCommand::RemoveLocalRecord {
                timestamp,
                target_label,
            } => {
                if let Some(pos) = self
                    .records
                    .0
                    .iter()
                    .position(|r| r.timestamp == timestamp && r.target_label == target_label)
                {
                    self.records.0.remove(pos);
                    self.report_save(self.records.save());
                }
            }
            WebCommand::ReconnectLocalRecord {
                target_key,
                target_label,
                device_id,
            } => {
                if !target_key.is_empty() && self.recents.0.contains_key(&target_key) {
                    self.connect_recent(&target_key);
                } else if let Some(id) = target_key.strip_prefix("server:") {
                    self.start_viewer(ConnectTarget::Server {
                        device_query: id.to_owned(),
                    });
                } else if !device_id.is_empty() && self.account.is_some() {
                    self.start_viewer(ConnectTarget::Server {
                        device_query: device_id,
                    });
                } else if !target_label.trim().is_empty() {
                    self.connect_input(target_label.trim(), false, None);
                }
            }
            WebCommand::UpdatePrefs {
                minimize_to_tray,
                swap_cmd_ctrl,
                invert_scroll,
                relative_mouse,
                default_codec,
                default_quality,
            } => {
                if let Some(v) = minimize_to_tray {
                    self.prefs.minimize_to_tray = v;
                }
                if let Some(v) = swap_cmd_ctrl {
                    self.prefs.default_swap_cmd_ctrl = v;
                }
                if let Some(v) = invert_scroll {
                    self.prefs.default_invert_scroll = v;
                }
                if let Some(v) = relative_mouse {
                    self.prefs.default_relative_mouse = v;
                }
                if let Some(v) = default_codec {
                    self.prefs.default_codec = v;
                }
                if let Some(v) = default_quality {
                    self.prefs.default_quality = v;
                }
                self.prefs.save();
            }
            WebCommand::RunHardwareDiag => {
                self.run_hardware_diag();
            }
            WebCommand::ExportDiagnostics => {
                if self.export.is_some() {
                    return;
                }
                let mut private_values = self.local_ips.clone();
                private_values.push(self.login_username.clone());
                private_values.push(self.prefs.direct_address.clone());
                for host in &self.known_hosts {
                    private_values.extend([
                        host.device_id.clone(),
                        host.name.clone(),
                        host.address.clone(),
                    ]);
                }
                if let Some(local) = &self.local_device {
                    private_values.push(local.name.clone());
                    private_values.push(local.identity.device_id.clone());
                }
                if let Some(server) = &self.server_config {
                    private_values.push(server.origin().to_string());
                }
                let input = bundle::Input {
                    summary: serde_json::json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "platform": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                        "host_running": lock_shared(&self.shared).host.running,
                        "screen_recording": self.tcc_perms.screen_recording,
                        "accessibility": self.tcc_perms.accessibility,
                    }),
                    private_values,
                };
                self.export_result = None;
                let proxy = self.proxy.clone();
                match bundle::Task::start(input, move || {
                    let _ = proxy.send_event(ViewerEvent::Wake);
                }) {
                    Ok(task) => self.export = Some(task),
                    Err(err) => self.export_result = Some(Err(format!("{err:#}"))),
                }
            }
            WebCommand::RevealPath { path } => {
                let _ = Command::new("open").arg("-R").arg(&path).spawn();
            }
            WebCommand::OpenLogFolder => {
                if let Err(error) = logging::open_directory() {
                    set_toast(&self.shared, &self.proxy, format!("{error:#}"), true);
                }
            }
            WebCommand::CheckUpdates => {
                if let Some(server) = &self.server_config {
                    self.check_updates(server.clone());
                }
            }
            WebCommand::CopyText { text, label } => {
                if copy_to_macos_clipboard(&text) {
                    let msg = label.unwrap_or_else(|| tr("已复制到剪贴板", "Copied to clipboard").to_owned());
                    set_toast(&self.shared, &self.proxy, msg, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_commands_deserialize_strictly() {
        let qc: WebCommand =
            serde_json::from_str(r#"{"type":"quickConnect","address":"1.2.3.4:28890","code":"ABCD","ask":false}"#)
                .unwrap();
        assert!(matches!(
            qc,
            WebCommand::QuickConnect { ref address, ref code, ask: false }
            if address == "1.2.3.4:28890" && code == "ABCD"
        ));

        let access: WebCommand =
            serde_json::from_str(r#"{"type":"updateAccess","enabled":true,"mode":"code_or_ask","grants":["view","control"]}"#)
                .unwrap();
        assert!(matches!(
            access,
            WebCommand::UpdateAccess { enabled: Some(true), mode: Some(ref m), .. } if m == "code_or_ask"
        ));

        let save: WebCommand =
            serde_json::from_str(r#"{"type":"saveServer","address":"https://example.com:8443","signIn":true,"username":"alice","password":"pw"}"#)
                .unwrap();
        assert!(matches!(
            save,
            WebCommand::SaveServer { sign_in: true, ref username, .. } if username == "alice"
        ));

        let rm: WebCommand = serde_json::from_str(
            r#"{"type":"removeLocalRecord","timestamp":1700000000,"targetLabel":"1.2.3.4:28890"}"#,
        )
        .unwrap();
        assert!(matches!(
            rm,
            WebCommand::RemoveLocalRecord { timestamp: 1700000000, ref target_label }
            if target_label == "1.2.3.4:28890"
        ));

        let reconn: WebCommand = serde_json::from_str(
            r#"{"type":"reconnectLocalRecord","targetKey":"server:dev1234567890abc","targetLabel":"WIN","deviceId":"dev1234567890abc"}"#,
        )
        .unwrap();
        assert!(matches!(
            reconn,
            WebCommand::ReconnectLocalRecord { ref target_key, ref device_id, .. }
            if target_key == "server:dev1234567890abc" && device_id == "dev1234567890abc"
        ));
    }
}
