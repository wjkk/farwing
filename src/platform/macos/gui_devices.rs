use super::*;
use crate::{account::power::PowerAction, features::host::wol, storage};
use std::collections::BTreeMap;

const RECENTS: &str = "macos_recents.json";
const RECORDS: &str = "macos_records.json";
const RECORD_LIMIT: usize = 200;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct RecentMeta {
    pinned: bool,
    remark: String,
    wol_mac: String,
    wol_ip: String,
    #[serde(default = "default_prefix")]
    wol_prefix: u8,
    last_connected: i64,
    host_name: String,
    device_id: String,
    platform: String,
    #[serde(skip)]
    trusted: bool,
}

fn default_prefix() -> u8 {
    24
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct RecentMetaStore(BTreeMap<String, RecentMeta>);

fn direct_key(address: &str) -> String {
    super::super::unlock::direct_target_key(address)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn known_key(host: &KnownHost) -> String {
    if host.address.is_empty() {
        format!("server:{}", host.device_id)
    } else {
        direct_key(&host.address)
    }
}

fn target_key(target: &ConnectTarget) -> String {
    match target {
        ConnectTarget::Direct { address, .. } => direct_key(address),
        ConnectTarget::Server { device_query } => format!("server:{device_query}"),
    }
}

fn address(key: &str) -> &str {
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

    fn save(&self) -> Result<()> {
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

    fn sorted(&self) -> Vec<String> {
        let mut rows: Vec<_> = self.0.iter().collect();
        rows.sort_by_key(|(_, meta)| std::cmp::Reverse((meta.pinned, meta.last_connected)));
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

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct ConnectionRecord {
    pub timestamp: i64,
    pub target_label: String,
    pub host_name: String,
    pub mode: String,
    pub auth_mode: String,
    pub outcome: String,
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
            ConnectTarget::Direct { code: Some(_), .. } => ("direct", "code"),
            ConnectTarget::Direct { ask: true, .. } => ("direct", "ask"),
            ConnectTarget::Direct { .. } => ("direct", "key"),
        };
        let timestamp = chrono::Utc::now().timestamp();
        let meta = self.recents.entry(target_key(target));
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
        self.records.push(ConnectionRecord {
            timestamp,
            target_label: target.display_label(),
            host_name: meta.host_name.clone(),
            mode: mode.into(),
            auth_mode: auth.into(),
            outcome: "launched".into(),
        });
        self.report_save(self.recents.save());
        self.report_save(self.records.save());
        self.sync_tray();
    }

    // Only one embedded viewer can be active. Its launch is the newest row.
    pub(super) fn update_record(&mut self, ending: bool) {
        let Some(record) = self.records.0.first_mut() else {
            return;
        };
        if record.outcome != "launched" {
            return;
        }
        if let Some(viewer) = &self.viewer
            && let Some((outcome, name, id, platform)) = viewer.connection_result()
        {
            record.outcome = outcome.into();
            if !name.is_empty() {
                record.host_name.clone_from(&name);
                let key = target_key(viewer.target());
                let meta = self.recents.entry(key);
                meta.host_name = name;
                meta.device_id = id;
                meta.platform = platform;
                self.report_save(self.recents.save());
                self.sync_tray();
            }
        } else if ending {
            record.outcome = if self.viewer.is_some() {
                "cancelled"
            } else {
                "failed"
            }
            .into();
        } else {
            return;
        }
        self.report_save(self.records.save());
    }

    pub(super) fn connect_recent(&mut self, key: &str) {
        let Some(meta) = self.recents.0.get(key) else {
            return;
        };
        let target = if let Some(id) = key.strip_prefix("server:") {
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
                code: None,
                ask,
            }
        };
        self.start_viewer(target);
    }

    pub(super) fn draw_recent(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.strong(tr("最近连接", "Recent"));
            if self.recents.0.is_empty() {
                ui.weak(tr("暂无最近连接", "No recent connections"));
            }
            for key in self.recents.sorted() {
                let meta = self.recents.0.get_mut(&key).unwrap();
                let mut changed = false;
                let mut connect = false;
                let mut remove = false;
                let mut wake = false;
                ui.push_id(&key, |ui| {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&meta.host_name);
                        ui.label(address(&key));
                        let pin = if meta.pinned {
                            tr("取消置顶", "Unpin")
                        } else {
                            tr("置顶", "Pin")
                        };
                        if ui.button(pin).clicked() {
                            meta.pinned = !meta.pinned;
                            changed = true;
                        }
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut meta.remark)
                                    .hint_text(tr("备注", "Remark"))
                                    .desired_width(120.0),
                            )
                            .changed();
                        connect = ui.button(tr("连接", "Connect")).clicked();
                        let open = self.details.as_ref() == Some(&key);
                        if ui.selectable_label(open, tr("详情", "Details")).clicked() {
                            self.details = (!open).then(|| key.clone());
                        }
                        remove = ui.button(tr("移除", "Remove")).clicked();
                    });
                    if self.details.as_ref() == Some(&key) {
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
                                    egui::TextEdit::singleline(&mut meta.wol_mac)
                                        .desired_width(145.0)
                                        .hint_text("02:00:00:00:00:01"),
                                )
                                .changed();
                            ui.label("IPv4");
                            changed |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut meta.wol_ip)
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
        });
    }

    fn wake_device(&self, mac: String, ip: String, prefix: u8) {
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

    pub(super) fn draw_server_device(&mut self, ui: &mut egui::Ui, dev: &DeviceInfo, owned: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&dev.alias);
            ui.label(format!(
                "{} · {} · {} {}",
                dev.device_id,
                dev.status_label(),
                dev.platform_label(),
                dev.version_name
            ));
            if ui
                .button(tr("经服务器连接", "Connect via server"))
                .clicked()
            {
                self.start_viewer(ConnectTarget::Server {
                    device_query: dev.device_id.clone(),
                });
            }
        });
        ui.weak(format!(
            "{} {}",
            tr("能力", "Capabilities"),
            dev.capabilities.join(", ")
        ));
        if !owned || dev.is_shared() {
            return;
        }
        let busy = lock_shared(&self.shared).power_busy;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for action in [
                    PowerAction::Wake,
                    PowerAction::Reboot,
                    PowerAction::Shutdown,
                ] {
                    let available = match action {
                        PowerAction::Wake => dev.is_offline() && dev.support_wol,
                        _ => dev.is_connected(),
                    };
                    if ui
                        .add_enabled(available, egui::Button::new(action.label()))
                        .clicked()
                    {
                        self.confirm_power = Some((dev.clone(), action));
                    }
                }
            });
            if let Some((device, action)) = &self.confirm_power
                && device.device_id == dev.device_id
            {
                let label = format!(
                    "{} {} · {} ({})?",
                    tr("确认", "Confirm"),
                    action.label(),
                    device.alias,
                    device.device_id
                );
                ui.horizontal_wrapped(|ui| {
                    ui.strong(label);
                    if ui.button(tr("确认执行", "Confirm action")).clicked() {
                        let (device, action) = self.confirm_power.take().unwrap();
                        self.power_device(device, action);
                    }
                    if ui.button(tr("取消", "Cancel")).clicked() {
                        self.confirm_power = None;
                    }
                });
            }
        });
    }

    fn power_device(&self, device: DeviceInfo, action: PowerAction) {
        let shared = self.shared.clone();
        lock_shared(&shared).power_busy = true;
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result = async {
                let client = AuthenticatedClient::from_saved_session()?;
                let receipt = crate::session::controller::power_owned_device(
                    &client, &device, action, || {},
                ).await;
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
