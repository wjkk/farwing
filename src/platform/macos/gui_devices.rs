use super::super::unlock;
use super::*;
use crate::account::assist::{AssistRequest, is_short_number, normalize_target};
use crate::{account::power::PowerAction, features::host::wol, storage};
use farwing_protocol::Platform;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DeviceTab {
    Mine,
    Nearby,
    Recent,
}

impl DeviceTab {
    pub(super) fn initial(signed_in: bool) -> Self {
        if signed_in { Self::Mine } else { Self::Nearby }
    }
}

const RECENTS: &str = "macos_recents.json";
const RECORDS: &str = "macos_records.json";
const RECORD_LIMIT: usize = 200;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RecentMeta {
    pub(super) pinned: bool,
    pub(super) favorite: bool,
    pub(super) remark: String,
    pub(super) wol_mac: String,
    pub(super) wol_ip: String,
    #[serde(default = "default_prefix")]
    pub(super) wol_prefix: u8,
    pub(super) last_connected: i64,
    pub(super) host_name: String,
    pub(super) device_id: String,
    pub(super) platform: String,
    #[serde(skip)]
    pub(super) trusted: bool,
}

fn default_prefix() -> u8 {
    24
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct RecentMetaStore(pub(super) BTreeMap<String, RecentMeta>);

fn direct_key(address: &str) -> String {
    super::super::unlock::direct_target_key(address)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn known_key(host: &KnownHost) -> String {
    if host.address.is_empty() {
        format!("server:{}", host.device_id)
    } else {
        direct_key(&host.address)
    }
}

fn target_key(target: &ConnectTarget) -> String {
    match target {
        ConnectTarget::Direct { address, .. } => direct_key(address),
        ConnectTarget::Assist { request, .. } => format!("assist:{}", request.target),
        ConnectTarget::Server { device_query } => format!("server:{device_query}"),
    }
}

pub(super) fn address(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_, address)| address)
}

impl RecentMetaStore {
    pub(super) fn load() -> Self {
        storage::path(RECENTS)
            .and_then(|path| storage::read(&path))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub(super) fn save(&self) -> Result<()> {
        storage::write(&storage::path(RECENTS)?, self)
    }

    fn entry(&mut self, key: String) -> &mut RecentMeta {
        self.0.entry(key).or_insert_with(|| RecentMeta {
            wol_prefix: default_prefix(),
            ..Default::default()
        })
    }

    pub(super) fn merge_known(&mut self, hosts: &[KnownHost]) {
        for meta in self.0.values_mut() {
            meta.trusted = false;
        }
        for host in hosts {
            let meta = self.entry(known_key(host));
            if host.last_seen < meta.last_connected
                && !meta.device_id.is_empty()
                && meta.device_id != host.device_id
            {
                continue;
            }
            meta.host_name.clone_from(&host.name);
            meta.device_id.clone_from(&host.device_id);
            meta.trusted = host.trusted;
            meta.last_connected = meta.last_connected.max(host.last_seen);
        }
    }

    pub(super) fn sorted(&self) -> Vec<String> {
        let mut rows: Vec<_> = self.0.iter().collect();
        rows.sort_by_key(|(_, meta)| {
            std::cmp::Reverse((meta.pinned, meta.favorite, meta.last_connected))
        });
        rows.into_iter().map(|(key, _)| key.clone()).collect()
    }

    pub(super) fn tray_items(&self) -> Vec<(String, String)> {
        self.sorted()
            .into_iter()
            .take(5)
            .map(|key| {
                let meta = &self.0[&key];
                let name = if meta.remark.trim().is_empty() {
                    &meta.host_name
                } else {
                    &meta.remark
                };
                let label = if name.is_empty() {
                    address(&key).into()
                } else {
                    format!("{name} · {}", address(&key))
                };
                (key, label)
            })
            .collect()
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ConnectionRecord {
    pub timestamp: i64,
    pub target_label: String,
    pub host_name: String,
    pub mode: String,
    pub auth_mode: String,
    pub outcome: String,
    pub target_key: String,
    pub device_id: String,
    pub platform: String,
    pub ended_at: i64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct ConnectionRecordStore(pub Vec<ConnectionRecord>);

impl ConnectionRecordStore {
    pub(super) fn load() -> Self {
        let mut records: Self = storage::path(RECORDS)
            .and_then(|path| storage::read(&path))
            .ok()
            .flatten()
            .unwrap_or_default();
        records.0.truncate(RECORD_LIMIT);
        records
    }

    pub(super) fn save(&self) -> Result<()> {
        storage::write(&storage::path(RECORDS)?, self)
    }

    fn push(&mut self, record: ConnectionRecord) {
        self.0.insert(0, record);
        self.0.truncate(RECORD_LIMIT);
    }
}

impl MacGuiApp {
    pub(super) fn report_save(&self, result: Result<()>) {
        if let Err(error) = result {
            set_toast(
                &self.shared,
                &self.proxy,
                format!("{} {error:#}", tr("保存失败", "Save failed")),
                true,
            );
        }
    }

    pub(super) fn record_launch(&mut self, target: &ConnectTarget) {
        let (mode, auth) = match target {
            ConnectTarget::Server { .. } => ("server", "account"),
            ConnectTarget::Assist { request, ask } => (
                "server",
                if *ask {
                    "ask"
                } else if request.has_code() {
                    "code"
                } else {
                    "key"
                },
            ),
            ConnectTarget::Direct { code: Some(_), .. } => ("direct", "code"),
            ConnectTarget::Direct { ask: true, .. } => ("direct", "ask"),
            ConnectTarget::Direct { .. } => ("direct", "key"),
        };
        let timestamp = chrono::Utc::now().timestamp();
        let key = target_key(target);
        let meta = self.recents.entry(key.clone());
        meta.last_connected = timestamp;
        if let ConnectTarget::Server { device_query } = target {
            let shared = lock_shared(&self.shared);
            meta.device_id.clone_from(device_query);
            if let Some(dev) = shared
                .server_devices
                .iter()
                .chain(&shared.server_shared)
                .find(|d| d.device_id == *device_query)
            {
                meta.host_name.clone_from(&dev.alias);
                meta.platform = dev.platform_label();
            }
        }
        let host_name = meta.host_name.clone();
        let device_id = meta.device_id.clone();
        let platform = meta.platform.clone();
        self.records.push(ConnectionRecord {
            timestamp,
            target_label: target.display_label(),
            host_name,
            mode: mode.into(),
            auth_mode: auth.into(),
            outcome: "launched".into(),
            target_key: key,
            device_id,
            platform,
            ended_at: 0,
        });
        self.report_save(self.recents.save());
        self.report_save(self.records.save());
        self.sync_tray();
    }

    // Only one embedded viewer can be active. Its launch is the newest row.
    pub(super) fn update_record(&mut self, ending: bool) {
        let mut changed = false;
        let mut recents_updated = false;
        let viewer_info = self
            .viewer
            .as_ref()
            .and_then(|v| v.connection_result().map(|res| (target_key(v.target()), res)));
        let has_viewer = self.viewer.is_some();

        if let Some(record) = self.records.0.first_mut() {
            if record.outcome != "launched" && record.outcome != "connected" {
                return;
            }
            if let Some((key, (outcome, name, id, platform))) = viewer_info {
                if record.outcome == "launched" {
                    record.outcome = outcome.into();
                    changed = true;
                }
                if !name.is_empty() && record.host_name != name {
                    record.host_name.clone_from(&name);
                    changed = true;
                }
                if !id.is_empty() && record.device_id != id {
                    record.device_id.clone_from(&id);
                    changed = true;
                }
                if !platform.is_empty() && record.platform != platform {
                    record.platform.clone_from(&platform);
                    changed = true;
                }
                if !name.is_empty() {
                    let meta = self.recents.entry(key);
                    if meta.host_name != name || meta.device_id != id || meta.platform != platform {
                        meta.host_name = name;
                        meta.device_id = id;
                        meta.platform = platform;
                        recents_updated = true;
                    }
                }
            }
            if ending {
                let now = chrono::Utc::now().timestamp();
                if record.outcome == "connected" {
                    record.outcome = "ended".into();
                    record.ended_at = now.max(record.timestamp);
                    changed = true;
                } else if record.outcome == "launched" {
                    record.outcome = if has_viewer { "cancelled" } else { "failed" }.into();
                    record.ended_at = now.max(record.timestamp);
                    changed = true;
                }
            }
        }
        if recents_updated {
            self.report_save(self.recents.save());
            self.sync_tray();
        }
        if changed {
            self.report_save(self.records.save());
        }
    }

    pub(super) fn connect_recent(&mut self, key: &str) {
        let Some(meta) = self.recents.0.get(key) else {
            return;
        };
        let target = if let Some(id) = key.strip_prefix("assist:") {
            let Ok(mut request) = AssistRequest::new(id, String::new()) else {
                return;
            };
            request.expected_publisher_id =
                (!meta.device_id.is_empty()).then(|| meta.device_id.clone());
            ConnectTarget::Assist {
                request,
                ask: false,
            }
        } else if let Some(id) = key.strip_prefix("server:") {
            ConnectTarget::Server {
                device_query: id.into(),
            }
        } else {
            // A guest code is never stored or reused for a different target.
            let ask = !meta.trusted;
            self.access_code.clear();
            self.prefs.direct_address = address(key).into();
            self.prefs.auth_mode = if ask {
                DirectAuthMode::Ask
            } else {
                DirectAuthMode::Key
            };
            self.prefs.save();
            ConnectTarget::Direct {
                address: address(key).into(),
                expected: (!meta.device_id.is_empty()).then(|| meta.device_id.clone()),
                code: None,
                ask,
            }
        };
        self.start_viewer(target);
    }

    pub(super) fn draw_devices(&mut self, ui: &mut egui::Ui) {
        use DeviceTab::*;
        if self.device_tab == Nearby
            && self
                .last_scan
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            self.scan_lan();
        }
        let (busy, nearby_count) = {
            let state = lock_shared(&self.shared);
            let busy = match self.device_tab {
                Nearby => state.lan_scanning,
                Mine => state.server_devices_loading,
                Recent => false,
            };
            (busy, state.lan_hosts.len())
        };
        cards::page_header(ui, Page::Devices.title(), "", |ui| {
            if busy {
                ui.add_sized([34.0, 34.0], egui::Spinner::new().size(18.0));
            } else if glyph(ui, Icon::Refresh, t().common.refresh, MUTED)
                .on_hover_text(t().common.refresh)
                .clicked()
            {
                match self.device_tab {
                    Nearby => self.scan_lan(),
                    Recent => self.refresh_local_snapshots(),
                    _ if self.account.is_some() => self.refresh_server_devices(),
                    _ => self.server_dialog = true,
                }
            }
        });
        self.connect_bar(ui);
        ui.add_space(12.0);
        let text = &t().center;
        let nearby = format!("{}  {nearby_count}", text.tab_nearby);
        self.device_tabs(ui, &nearby);
        ui.add_space(12.0);
        if self.device_tab == Mine && self.account.is_none() {
            self.locked_card(ui);
            return;
        }
        input(ui, &mut self.device_search, text.search_devices, false);
        ui.add_space(4.0);
        let query = self.device_search.trim().to_lowercase();
        controls::page_scroll(("devices", self.device_tab)).show(ui, |ui| match self.device_tab {
            Nearby => self.nearby(ui, &query),
            Recent => self.draw_recent(ui, &query),
            Mine => {
                let (devices, error) = {
                    let state = lock_shared(&self.shared);
                    (
                        state.server_devices.clone(),
                        state.server_devices_error.clone(),
                    )
                };
                if let Some(error) = error {
                    cards::banner(ui, &error, cards::Tone::Warning);
                }
                let mut found = false;
                for dev in devices
                    .iter()
                    .filter(|d| matches(&query, &[&d.alias, &d.device_id, &d.platform_label()]))
                {
                    found = true;
                    ui.push_id(&dev.device_id, |ui| self.draw_server_device(ui, dev, true));
                }
                if !found {
                    empty(
                        ui,
                        if busy {
                            text.loading_devices
                        } else {
                            tr("暂无设备", "No devices")
                        },
                    );
                }
            }
        });
        if let Some((device, action)) = &self.confirm_power {
            let label = format!(
                "{} · {} ({})",
                action.label(),
                device.alias,
                device.device_id
            );
            if let Some(confirmed) = cards::confirm(
                ui.ctx(),
                "remote-power",
                action.label(),
                &label,
                tr("确认执行", "Confirm action"),
            ) {
                let (device, action) = self.confirm_power.take().unwrap();
                if confirmed {
                    self.power_device(device, action);
                }
            }
        }
    }

    fn device_tabs(&mut self, ui: &mut egui::Ui, nearby: &str) {
        use DeviceTab::*;
        let text = &t().center;
        if tabs(
            ui,
            &mut self.device_tab,
            &[
                (Mine, text.tab_mine),
                (Nearby, nearby),
                (Recent, text.tab_recent),
            ],
        ) {
            self.device_search.clear();
            self.confirm_power = None;
            if self.device_tab == Nearby {
                self.scan_lan();
            }
        }
    }

    fn connect_bar(&mut self, ui: &mut egui::Ui) {
        let text = &t().center;
        let mut connect = false;
        let mut ask = self.prefs.auth_mode == DirectAuthMode::Ask;
        cards::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let response = ui.add_sized(
                    [ui.available_width() - 92.0, theme::CONTROL_HEIGHT],
                    singleline_input(&mut self.prefs.direct_address).hint_text(text.target_hint),
                );
                if response.changed() {
                    self.access_code.clear();
                }
                connect = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                connect |= ui
                    .add_enabled(
                        !self.prefs.direct_address.trim().is_empty(),
                        primary(t().common.connect),
                    )
                    .clicked();
            });
            self.sync_unlock_form();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(text.access_code)
                        .size(theme::SMALL)
                        .color(MUTED),
                );
                let label = tr("Windows 锁屏密码", "Windows password");
                let measure = |text: &str, size| {
                    ui.painter()
                        .layout_no_wrap(text.into(), FontId::proportional(size), TEXT)
                        .size()
                        .x
                };
                let reserved = measure(label, theme::SMALL)
                    + measure(text.ask_for_approval, theme::BODY)
                    + 88.0;
                let width = (ui.available_width() - reserved).clamp(90.0, 220.0);
                let response = ui
                    .add_enabled_ui(!ask, |ui| {
                        ui.add_sized(
                            [width, theme::CONTROL_HEIGHT],
                            singleline_input(&mut self.access_code)
                                .password(true)
                                .hint_text(t().common.optional),
                        )
                    })
                    .inner;
                connect |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(8.0);
                if ui.checkbox(&mut ask, text.ask_for_approval).changed() {
                    self.prefs.auth_mode = if ask {
                        DirectAuthMode::Ask
                    } else {
                        DirectAuthMode::Code
                    };
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    controls::configure(ui.style_mut(), theme::COMPACT_HEIGHT);
                    let color = if self.unlock_has_saved { GREEN } else { MUTED };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).small().color(color))
                                .selected(self.unlock_edit_open),
                        )
                        .clicked()
                    {
                        self.unlock_edit_open = !self.unlock_edit_open;
                        self.unlock_password_input.clear();
                    }
                });
            });
            if self.unlock_edit_open {
                self.unlock_editor(ui);
            }
        });
        if connect {
            let address = self.prefs.direct_address.trim().to_owned();
            self.connect_input(&address, ask, None);
        }
    }

    pub(super) fn connect_input(&mut self, address: &str, ask: bool, expected: Option<String>) {
        let code = if ask { "" } else { self.access_code.trim() };
        let target = if let Ok(id) = normalize_target(address) {
            let state = lock_shared(&self.shared);
            let account_device = state
                .server_devices
                .iter()
                .chain(&state.server_shared)
                .any(|d| d.device_id == id);
            let local = state
                .lan_hosts
                .iter()
                .find(|h| h.announce.device_id == id)
                .map(|h| h.target().to_string());
            drop(state);
            if account_device && code.is_empty() && !ask {
                ConnectTarget::Server { device_query: id }
            } else if let Some(address) = local.or_else(|| {
                self.known_hosts
                    .iter()
                    .find(|h| {
                        self.server_config.is_none() && h.device_id == id && !h.address.is_empty()
                    })
                    .map(|h| h.address.clone())
            }) {
                ConnectTarget::Direct {
                    address,
                    expected: Some(id),
                    code: (!code.is_empty()).then(|| code.to_owned()),
                    ask,
                }
            } else if self.server_config.is_some() {
                match AssistRequest::new(&id, code.to_owned()) {
                    Ok(request) => ConnectTarget::Assist { request, ask },
                    Err(error) => {
                        set_toast(&self.shared, &self.proxy, error.to_string(), true);
                        return;
                    }
                }
            } else {
                set_toast(
                    &self.shared,
                    &self.proxy,
                    if is_short_number(&id) {
                        t().center.short_number_needs_server
                    } else {
                        tr(
                            "未找到设备，请输入地址或设置服务器",
                            "Device not found. Enter an address or set up a server.",
                        )
                    },
                    true,
                );
                return;
            }
        } else {
            if let Err(error) = direct::Target::parse(address) {
                set_toast(
                    &self.shared,
                    &self.proxy,
                    format!("{} · {error}", t().center.unrecognized_target),
                    true,
                );
                return;
            }
            ConnectTarget::Direct {
                address: address.to_owned(),
                expected,
                code: (!code.is_empty()).then(|| code.to_owned()),
                ask,
            }
        };
        self.prefs.auth_mode = if ask {
            DirectAuthMode::Ask
        } else if code.is_empty() {
            DirectAuthMode::Key
        } else {
            DirectAuthMode::Code
        };
        self.access_code.clear();
        self.prefs.save();
        self.start_viewer(target);
    }

    fn nearby(&mut self, ui: &mut egui::Ui, query: &str) {
        let (hosts, error) = {
            let state = lock_shared(&self.shared);
            (state.lan_hosts.clone(), state.lan_error.clone())
        };
        if let Some(error) = error {
            cards::banner(ui, &error, cards::Tone::Warning);
        }
        let mut found = false;
        for host in hosts {
            let addr = host.target().to_string();
            let dev = &host.announce;
            if !matches(
                query,
                &[&dev.name, &dev.device_id, &addr, dev.platform.as_str()],
            ) {
                continue;
            }
            found = true;
            let row = Row {
                title: &dev.name,
                platform: dev.platform,
                status: Some((tr("在线", "Online"), GREEN)),
                chips: &[],
                grants: None,
                detail: &format!(
                    "{} · {addr}",
                    crate::account::api::device_id_text(&dev.device_id)
                ),
                selected: false,
            };
            let mut connect = false;
            let mut fill = false;
            let clicked = device_row(ui, &row, |ui| {
                connect = ui.add(primary(t().common.connect)).clicked();
                fill = ui
                    .add(controls::secondary(tr("填入地址", "Use address")))
                    .clicked();
            });
            if clicked || fill || connect {
                if self.prefs.direct_address != addr {
                    self.access_code.clear();
                }
                self.prefs.direct_address = addr.clone();
                self.prefs.save();
            }
            if connect {
                self.connect_input(
                    &addr,
                    self.prefs.auth_mode == DirectAuthMode::Ask,
                    Some(dev.device_id.clone()),
                );
                break;
            }
        }
        if !found {
            empty(ui, t().center.no_nearby_devices);
        }
    }

    pub(super) fn sync_unlock_form(&mut self) {
        let addr = &self.prefs.direct_address;
        let key = if let Ok(id) = normalize_target(addr) {
            if is_short_number(&id) {
                unlock::server_target_key(&id)
            } else {
                unlock::device_key(&id)
            }
        } else {
            unlock::direct_target_key(addr)
        }
        .unwrap_or_default();
        if self.unlock_loaded_key == key {
            return;
        }
        self.unlock_password_input.clear();
        let saved = if key.is_empty() {
            None
        } else {
            unlock::load(&key).ok().flatten()
        };
        self.unlock_has_saved = saved.is_some();
        self.unlock_auto_enabled = saved.is_none_or(|c| c.auto_unlock);
        self.unlock_loaded_key = key;
    }

    pub(super) fn unlock_editor(&mut self, ui: &mut egui::Ui) {
        self.sync_unlock_form();
        ui.horizontal_wrapped(|ui| {
            let key = &self.unlock_loaded_key;
            let hint = if self.unlock_has_saved {
                tr("留空沿用旧密码", "Keep saved password")
            } else {
                tr("Windows 登录密码", "Windows password")
            };
            ui.add(
                singleline_input(&mut self.unlock_password_input)
                    .password(true)
                    .desired_width(180.0)
                    .hint_text(hint),
            );
            ui.checkbox(
                &mut self.unlock_auto_enabled,
                tr("连接时自动解锁", "Auto-unlock"),
            );
            if ui
                .add_enabled(!key.is_empty(), primary(tr("保存", "Save")))
                .clicked()
            {
                let result = (|| -> Result<()> {
                    let password = if self.unlock_password_input.is_empty() {
                        unlock::load(key)?
                            .context(tr(
                                "请先输入 Windows 登录密码",
                                "Enter the Windows password",
                            ))?
                            .password
                    } else {
                        self.unlock_password_input.clone()
                    };
                    unlock::save(
                        key,
                        &unlock::UnlockCredential {
                            password,
                            auto_unlock: self.unlock_auto_enabled,
                        },
                    )
                })();
                match result {
                    Ok(()) => {
                        self.unlock_has_saved = true;
                        self.unlock_password_input.clear();
                        self.unlock_edit_open = false;
                        set_toast(
                            &self.shared,
                            &self.proxy,
                            tr(
                                "密码已保存到本机保险库",
                                "Password saved in the local vault",
                            ),
                            false,
                        );
                    }
                    Err(error) => self.report_save(Err(error)),
                }
            }
            if self.unlock_has_saved && ui.button(tr("清除", "Clear")).clicked() {
                match unlock::delete(key) {
                    Ok(()) => {
                        self.unlock_has_saved = false;
                        self.unlock_password_input.clear();
                        self.unlock_auto_enabled = true;
                    }
                    Err(error) => self.report_save(Err(error)),
                }
            }
        });
    }

    fn draw_recent(&mut self, ui: &mut egui::Ui, query: &str) {
        let mut found = false;
        for key in self.recents.sorted() {
            let meta = self.recents.0.get_mut(&key).unwrap();
            if !matches(
                query,
                &[
                    &meta.host_name,
                    &meta.device_id,
                    &meta.remark,
                    address(&key),
                ],
            ) {
                continue;
            }
            found = true;
            let mut changed = false;
            let mut connect = false;
            let mut remove = false;
            let mut wake = false;
            ui.push_id(&key, |ui| {
                let title = if !meta.remark.trim().is_empty() {
                    &meta.remark
                } else if !meta.host_name.is_empty() {
                    &meta.host_name
                } else {
                    address(&key)
                };
                let mut chips = Vec::new();
                if meta.pinned {
                    chips.push((tr("已置顶", "Pinned"), BLUE));
                }
                if meta.favorite {
                    chips.push((t().center.favorite, AMBER));
                }
                if meta.trusted {
                    chips.push((tr("已信任", "Trusted"), GREEN));
                }
                let open = self.details.as_ref() == Some(&key);
                let row = Row {
                    title,
                    platform: Platform::parse(&meta.platform).unwrap_or(Platform::Unknown),
                    chips: &chips,
                    grants: None,
                    status: None,
                    detail: &format!(
                        "{} · {} · {}",
                        address(&key),
                        meta.host_name,
                        cards::when(meta.last_connected)
                    ),
                    selected: open,
                };
                let mut edit = false;
                let clicked = device_row(ui, &row, |ui| {
                    connect = ui.add(primary(t().common.connect)).clicked();
                    edit = glyph(ui, Icon::Edit, tr("详情与备注", "Details and note"), MUTED)
                        .on_hover_text(tr("详情与备注", "Details and note"))
                        .clicked();
                    if ui
                        .button(if meta.pinned {
                            tr("取消置顶", "Unpin")
                        } else {
                            tr("置顶", "Pin")
                        })
                        .clicked()
                    {
                        meta.pinned = !meta.pinned;
                        changed = true;
                    }
                });
                if clicked || edit {
                    self.details = (!open).then(|| key.clone());
                }
                if self.details.as_ref() == Some(&key) {
                    cards::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            changed |= ui
                                .add(
                                    singleline_input(&mut meta.remark)
                                        .hint_text(tr("备注", "Note")),
                                )
                                .changed();
                            if ui
                                .button(if meta.favorite {
                                    t().center.remove_favorite
                                } else {
                                    t().center.add_to_favorites
                                })
                                .clicked()
                            {
                                meta.favorite = !meta.favorite;
                                changed = true;
                            }
                            remove = ui.button(t().common.remove).clicked();
                        });
                        let unknown = tr("未知", "Unknown");
                        let id = if meta.device_id.is_empty() {
                            unknown
                        } else {
                            &meta.device_id
                        };
                        let os = if meta.platform.is_empty() {
                            unknown
                        } else {
                            &meta.platform
                        };
                        let trust = if key.starts_with("server:") {
                            tr("账号授权", "Account access")
                        } else if meta.trusted {
                            tr("已信任", "Trusted")
                        } else {
                            tr("访客", "Guest")
                        };
                        ui.label(format!(
                            "{} {id} · {} {} · {os} · {trust}",
                            tr("设备 ID", "Device ID"),
                            tr("地址", "Address"),
                            address(&key)
                        ));
                        ui.horizontal_wrapped(|ui| {
                            ui.label("WoL MAC");
                            changed |= ui
                                .add(
                                    singleline_input(&mut meta.wol_mac)
                                        .desired_width(145.0)
                                        .hint_text("02:00:00:00:00:01"),
                                )
                                .changed();
                            ui.label("IPv4");
                            changed |= ui
                                .add(
                                    singleline_input(&mut meta.wol_ip)
                                        .desired_width(110.0)
                                        .hint_text(tr("可选", "Optional")),
                                )
                                .changed();
                            ui.label("/");
                            changed |= ui
                                .add(egui::DragValue::new(&mut meta.wol_prefix).range(1..=30))
                                .changed();
                            wake = ui
                                .button(tr("发送 WoL 唤醒包", "Send WoL packet"))
                                .clicked();
                        });
                    });
                }
            });
            if wake {
                let (mac, ip, prefix) =
                    (meta.wol_mac.clone(), meta.wol_ip.clone(), meta.wol_prefix);
                self.wake_device(mac, ip, prefix);
            }
            if remove {
                let id = &self.recents.0[&key].device_id;
                if self
                    .known_hosts
                    .iter()
                    .any(|h| h.device_id == *id && known_key(h) == key)
                    && let Err(error) = direct::store::forget_host(id)
                {
                    self.report_save(Err(error));
                    continue;
                }
                self.recents.0.remove(&key);
                self.details = None;
                changed = true;
            }
            if changed {
                self.report_save(self.recents.save());
                self.sync_tray();
            }
            if connect {
                self.connect_recent(&key);
                break;
            }
        }
        if !found {
            empty(ui, tr("暂无最近连接", "No recent connections"));
        }
    }

    pub(super) fn wake_device(&self, mac: String, ip: String, prefix: u8) {
        let shared = self.shared.clone();
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result = async {
                let network = if ip.trim().is_empty() {
                    None
                } else {
                    Some((ip.trim().parse()?, prefix))
                };
                wol::send_magic_packet(&mac, network).await
            }
            .await;
            match result {
                Ok(count) => set_toast(
                    &shared,
                    &proxy,
                    (crate::i18n::t().session.wake_packets_sent)(count),
                    false,
                ),
                Err(err) => set_toast(&shared, &proxy, format!("WoL · {err:#}"), true),
            }
        });
    }

    fn draw_server_device(&mut self, ui: &mut egui::Ui, dev: &DeviceInfo, owned: bool) {
        let detail = format!(
            "{} · {} · {}",
            crate::account::api::device_id_text(&dev.device_id),
            dev.platform_label(),
            dev.version_name
        );
        let row = Row {
            title: &dev.alias,
            platform: dev.platform,
            status: Some((
                dev.status_label(),
                if dev.is_connected() { GREEN } else { MUTED },
            )),
            chips: &[],
            grants: dev.is_shared().then_some(dev.granted.as_slice()),
            detail: &detail,
            selected: false,
        };
        let busy = lock_shared(&self.shared).power_busy;
        device_row(ui, &row, |ui| {
            if ui
                .add(primary(t().common.connect))
                .on_hover_text(dev.capabilities.join(", "))
                .clicked()
            {
                self.start_viewer(ConnectTarget::Server {
                    device_query: dev.device_id.clone(),
                });
            }
            if owned && !dev.is_shared() {
                ui.menu_button(tr("电源", "Power"), |ui| {
                    for action in [
                        PowerAction::Wake,
                        PowerAction::Reboot,
                        PowerAction::Shutdown,
                    ] {
                        let allowed = if matches!(action, PowerAction::Wake) {
                            dev.is_offline() && dev.support_wol
                        } else {
                            dev.is_connected()
                        };
                        if ui
                            .add_enabled(!busy && allowed, egui::Button::new(action.label()))
                            .clicked()
                        {
                            self.confirm_power = Some((dev.clone(), action));
                            ui.close();
                        }
                    }
                });
            }
        });
    }

    pub(super) fn power_device(&self, device: DeviceInfo, action: PowerAction) {
        let shared = self.shared.clone();
        lock_shared(&shared).power_busy = true;
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result = async {
                let client = AuthenticatedClient::from_saved_session()?;
                let receipt =
                    crate::session::controller::power_owned_device(&client, &device, action, || {})
                        .await;
                client.close().await;
                receipt
            }
            .await;
            lock_shared(&shared).power_busy = false;
            match result {
                Ok(receipt) => set_toast(
                    &shared,
                    &proxy,
                    receipt.summary(action),
                    receipt.local_packets == Some(0),
                ),
                Err(err) => set_toast(&shared, &proxy, format!("{err:#}"), true),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_then_newest_including_known_hosts() {
        let mut store = RecentMetaStore::default();
        store.entry(direct_key("pc")).pinned = true;
        store.entry("server:old".into()).pinned = true;
        store.entry("server:new".into()).last_connected = 30;
        store.entry("server:other".into()).last_connected = 20;
        store.merge_known(&[KnownHost {
            address: format!("pc:{}", farwing_protocol::direct::DEFAULT_PORT),
            last_seen: 10,
            ..Default::default()
        }]);
        assert_eq!(
            store.sorted(),
            [
                direct_key("pc"),
                "server:old".into(),
                "server:new".into(),
                "server:other".into()
            ]
        );
    }

    #[test]
    fn newest_two_hundred_records_round_trip() {
        let mut records = ConnectionRecordStore::default();
        for timestamp in 0..205 {
            records.push(ConnectionRecord {
                timestamp,
                target_label: "pc".into(),
                host_name: "主机".into(),
                mode: "direct".into(),
                auth_mode: "key".into(),
                outcome: "connected".into(),
                ..Default::default()
            });
        }
        let json = serde_json::to_vec(&records).unwrap();
        let saved: ConnectionRecordStore = serde_json::from_slice(&json).unwrap();
        assert_eq!(saved.0, records.0);
        assert_eq!(saved.0.len(), 200);
        assert_eq!(saved.0[0].timestamp, 204);
        assert_eq!(saved.0[199].timestamp, 5);
    }
}
