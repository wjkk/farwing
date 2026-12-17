//! Local host, guest access and direct trust management.
use super::*;
use crate::account::api::device_id_text;
use crate::features::host::{
    Handle,
    assist::{Mode, Passwords, Rotation, Settings},
};
use crate::transport::direct::store;

/// The identity card's columns: what a row is, its value, what that means.
const LABEL_COLUMN: f32 = 72.0;
/// Room at the end of a row for its action.
const ACTION_COLUMN: f32 = 180.0;

/// The label column's width: at least [`LABEL_COLUMN`], wide enough for
/// every label in the current language.
fn label_column(ui: &egui::Ui) -> f32 {
    let text = &t().center;
    [
        text.device_id,
        text.short_number,
        text.lan,
        text.background_service,
        tr("系统权限", "Permissions"),
    ]
    .into_iter()
    .map(|label| {
        ui.painter()
            .layout_no_wrap(label.into(), FontId::proportional(theme::BODY), MUTED)
            .size()
            .x
            + 12.0
    })
    .fold(LABEL_COLUMN, f32::max)
}

/// A row of the identity card, its three columns lined up with the others.
fn field(
    ui: &mut egui::Ui,
    label_width: f32,
    label: &str,
    value: impl FnOnce(&mut egui::Ui),
    meaning: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(label_width, theme::CONTROL_HEIGHT),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_size(vec2(label_width, theme::CONTROL_HEIGHT));
                ui.label(RichText::new(label).color(MUTED));
            },
        );
        let width = (ui.available_width() - ACTION_COLUMN).max(230.0);
        ui.allocate_ui_with_layout(
            vec2(width, theme::CONTROL_HEIGHT),
            egui::Layout::left_to_right(Align::Center).with_main_wrap(true),
            |ui| {
                ui.set_min_size(vec2(width, theme::CONTROL_HEIGHT));
                value(ui);
            },
        );
        ui.with_layout(egui::Layout::right_to_left(Align::Center), meaning);
    });
}

fn copy_chip(ui: &mut egui::Ui, text: &str, value: &str) {
    let width = ui
        .painter()
        .layout_no_wrap(text.into(), FontId::monospace(theme::BODY), TEXT)
        .size()
        .x
        + 24.0;
    assist_components::copy_value(
        ui,
        value,
        vec2(width.max(92.0), theme::CONTROL_HEIGHT),
        RichText::new(text).monospace().size(theme::BODY),
        Some(value),
        t().common.click_to_copy,
        t().common.copied,
    );
}

pub(super) fn permission_settings(screen: bool) {
    open_macos_url(if screen {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    } else {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
    });
}

struct CardAction {
    enabled: bool,
    settings: bool,
    refresh: bool,
    retry: bool,
}

/// An invitation to connect to this device, with what the other side needs;
/// `server`: the origin of the server this device is reached through.
pub(super) fn share_text(device_id: &str, short: &str, settings: &Settings, server: Option<&str>) -> String {
    let words = &t().center;
    let mut lines = vec![
        words.share_intro.to_owned(),
        String::new(),
        (words.share_device_id)(&crate::account::api::device_id_text(device_id)),
    ];
    if !short.is_empty() {
        lines.push((words.share_short_number)(&assist_components::grouped_id(
            short,
        )));
    }
    if !settings.mode.needs_password() {
        lines.push(words.share_no_code.to_owned());
    } else {
        lines.push(if settings.passwords == Passwords::Custom {
            words.share_code_separately.to_owned()
        } else {
            (words.share_code)(&settings.code)
        });
        if settings.mode.needs_confirmation() {
            lines.push(words.share_also_approve.to_owned());
        }
    }
    lines.push(String::new());
    lines.push(words.share_how_to.to_owned());
    if let Some(server) = server {
        lines.push((words.share_browser)(&visit_link(
            server, device_id, settings,
        )));
    }
    lines.join("\n")
}

/// The web console's visitor page with this device and its access code
/// filled in. The code goes in the fragment, which browsers do not send to
/// the server.
fn visit_link(server: &str, device_id: &str, settings: &Settings) -> String {
    let mut link = format!("{server}/visit?id={device_id}");
    if !settings.mode.needs_password() {
        link.push_str("&confirm=1");
    } else if settings.passwords != Passwords::Custom {
        link.push_str("#code=");
        link.extend(url::form_urlencoded::byte_serialize(
            settings.code.as_bytes(),
        ));
    }
    link
}

/// The access code: on or off, the code to tell others, how it is checked.
fn access_code_card(
    ui: &mut egui::Ui,
    snapshot: &crate::features::host::assist::Snapshot,
    allowed: bool,
    saving: bool,
    server: Option<&str>,
    show_code: &mut bool,
    save_error: Option<&str>,
    device_id: &str,
) -> CardAction {
    let mut action = CardAction {
        enabled: snapshot.settings.enabled,
        settings: false,
        refresh: false,
        retry: false,
    };
    let settings = &snapshot.settings;
    let text = &t().center;
    super::cards::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(text.connect_with_code).strong());
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!saving, |ui| {
                    crate::ui::controls::service_switch(ui, &mut action.enabled);
                });
                action.settings =
                    glyph(ui, Icon::Settings, text.access_code_settings, MUTED).clicked();
            });
        });
        let enabled = allowed && action.enabled;
        if !enabled {
            *show_code = false;
        }
        if action.enabled {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let password = if settings.passwords == Passwords::Custom {
                    &settings.custom_code
                } else {
                    &settings.code
                };
                let label = if !settings.mode.needs_password() {
                    text.access_code
                } else {
                    settings.passwords.label()
                };
                ui.label(RichText::new(label).color(MUTED));
                let code = if !settings.mode.needs_password() {
                    text.no_access_code_needed
                } else if *show_code && enabled {
                    password.as_str()
                } else {
                    "••••••••"
                };
                assist_components::copy_value(
                    ui,
                    "access-code",
                    vec2(200.0, theme::CONTROL_HEIGHT),
                    RichText::new(code)
                        .monospace()
                        .size(theme::DIALOG_TITLE)
                        .color(if enabled { TEXT } else { MUTED }),
                    (enabled && settings.mode.needs_password() && !password.is_empty())
                        .then_some(password.as_str()),
                    text.copy_access_code,
                    text.access_code_copied,
                );
                if settings.mode.needs_password() {
                    ui.add_enabled_ui(enabled, |ui| {
                        crate::ui::controls::visibility_button(ui, show_code);
                    });
                    if settings.passwords.random() {
                        action.refresh = ui
                            .add_enabled_ui(enabled && !saving, |ui| {
                                glyph(ui, Icon::Refresh, text.new_temporary_code, MUTED)
                            })
                            .inner
                            .clicked();
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let copied_id = ui.id().with("access-share-copied");
                    let copied = ui
                        .ctx()
                        .data(|data| data.get_temp::<Instant>(copied_id))
                        .filter(|at| at.elapsed() < Duration::from_secs(2));
                    if ui
                        .add_enabled(
                            enabled,
                            controls::centered_button(if copied.is_some() {
                                t().common.copied
                            } else {
                                text.copy_invitation
                            })
                            .min_size(vec2(theme::ASSIST_SHARE_WIDTH, theme::CONTROL_HEIGHT)),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(share_text(
                            device_id,
                            &snapshot.connect_id,
                            settings,
                            server,
                        ));
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(copied_id, Instant::now()));
                        ui.ctx().request_repaint_after(Duration::from_secs(2));
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new((text.guests_can_in_mode)(settings.mode.label()))
                        .size(theme::SMALL)
                        .color(MUTED),
                );
                super::cards::caps_icons(ui, &settings.grants(), text.no_permissions);
            });
        }
        if action.enabled && !allowed {
            ui.colored_label(AMBER, text.allow_connections_off);
        }
        if let Some(error) = save_error {
            ui.colored_label(AMBER, (text.settings_not_saved)(error));
        }
        if let Some(error) = &snapshot.error {
            ui.horizontal(|ui| {
                ui.colored_label(AMBER, error);
                action.retry = ui
                    .add(crate::ui::controls::secondary(t().common.retry))
                    .clicked();
            });
        }
    });
    action
}

impl MacGuiApp {
    pub(super) fn host_request(&mut self, ctx: &egui::Context) {
        let Some(host) = lock_shared(&self.shared).host_handle.clone() else {
            return;
        };
        host.assistance.touch_ui();
        let Some(request) = host.assistance.snapshot().pending else {
            return;
        };
        let title = if request.pairing.is_some() {
            tr("配对并信任设备", "Pair and trust device")
        } else if request.control {
            tr("请求键鼠控制", "Control request")
        } else {
            tr("请求连接本机", "Connection request")
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::new(("host-request", &request.id)))
            .frame(dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(theme::MESSAGE_DIALOG_WIDTH);
                controls::dialog_header(ui, title, controls::DialogIcon::Info, false);
                ui.strong(&request.name);
                ui.monospace(device_id_text(&request.device_id));
                if let Some(code) = &request.pairing {
                    ui.label(t().center.compare_pairing_code);
                    ui.monospace(code);
                }
                let (allow, reject) = controls::dialog_actions(
                    ui,
                    Some(
                        controls::DialogAction::new(tr("允许", "Allow"))
                            .enabled(!request.responding),
                    ),
                    Some(tr("拒绝", "Deny")),
                );
                if allow || reject {
                    answer = Some(allow);
                }
            });
        if !request.responding && (answer.is_some() || modal.should_close()) {
            self.report_save(host.assistance.answer(
                request.id,
                request.token,
                answer.unwrap_or(false),
                false,
            ));
        }
    }

    pub(super) fn host_handle(&mut self) -> Option<Handle> {
        if self.host_cancel.is_some() {
            return lock_shared(&self.shared).host_handle.clone();
        }
        let device = self.local_device.as_ref()?;
        Some(
            self.idle_host
                .get_or_insert_with(|| {
                    if !self.prefs.host_serverless
                        && let Some((id, _)) = &self.account
                    {
                        Handle::load(id, &device.identity.device_id)
                    } else {
                        Handle::load_guest(&device.identity.client_id)
                    }
                })
                .clone(),
        )
    }

    pub(super) fn draw_host(&mut self, ui: &mut egui::Ui, state: &HostRuntimeState) {
        cards::page_header(ui, Page::ThisDevice.title(), "", |_| {});
        let handle = self.host_handle();
        controls::page_scroll("this-device").show(ui, |ui| {
            if let Some(error) = &state.last_error {
                cards::banner(ui, error, cards::Tone::Warning);
            }
            let Some(host) = handle else {
                if state.starting {
                    ui.spinner();
                } else {
                    cards::banner(
                        ui,
                        tr(
                            "无法读取本机身份，请检查钥匙串访问权限。",
                            "Check access to this device in Keychain.",
                        ),
                        cards::Tone::Warning,
                    );
                }
                return;
            };
            self.identity_card(ui, state, &host);
            cards::section_heading(ui, t().center.access_code, None, |_| {});
            let snapshot = host.assistance.snapshot();
            let status = host.status();
            let server = self
                .server_config
                .as_ref()
                .filter(|_| !self.prefs.host_serverless)
                .map(|s| s.origin());
            let id = self
                .local_device
                .as_ref()
                .map_or("", |d| d.identity.device_id.as_str());
            let action = access_code_card(
                ui,
                &snapshot,
                state.running,
                status.saving,
                server,
                &mut self.show_code,
                status.settings_error.as_deref(),
                id,
            );
            if action.settings {
                self.access_editor = !self.access_editor;
                self.custom_code.clear();
            }
            if action.retry {
                self.report_save(host.assistance.refresh());
            }
            let mut settings = snapshot.settings;
            settings.enabled = action.enabled;
            if action.refresh || (settings.enabled && settings.code.is_empty()) {
                settings.refresh_code();
            }
            if self.access_editor {
                cards::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.edit_access(ui, &mut settings);
                });
            }
            self.save_access(&host, settings);
            self.trusted_section(ui);
        });
    }

    fn identity_card(&mut self, ui: &mut egui::Ui, state: &HostRuntimeState, host: &Handle) {
        let Some(device) = &self.local_device else {
            return;
        };
        let text = &t().center;
        let id = &device.identity.device_id;
        let installed = self.service_status.as_ref().is_some_and(|s| s.installed);
        let mut allowed = state.running || state.starting;
        let mut toggle = false;
        let mut manage = false;
        cards::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let width = label_column(ui);
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                controls::status_dot(
                    ui.painter(),
                    dot.center(),
                    4.5,
                    if state.running { GREEN } else { MUTED },
                    state.running,
                );
                let name = ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - 320.0).max(90.0));
                    ui.add(
                        egui::Label::new(RichText::new(&device.name).size(theme::SECTION).strong())
                            .truncate(),
                    )
                    .on_hover_text(&device.name);
                });
                if installed {
                    cards::chip(ui, text.background_service, BLUE);
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    toggle = controls::service_switch(ui, &mut allowed).changed();
                    ui.label(tr("允许连接本机", "Allow connections"));
                    if state.starting {
                        ui.spinner();
                    }
                });
                name.response.on_hover_text(&state.codecs_label);
            });
            ui.add_space(8.0);
            field(
                ui,
                width,
                text.device_id,
                |ui| copy_chip(ui, &device_id_text(id), id),
                |ui| {
                    let key = device.identity.public_key();
                    if ui
                        .add(controls::secondary(tr(
                            "复制信任命令",
                            "Copy trust command",
                        )))
                        .on_hover_text(&key)
                        .clicked()
                    {
                        ui.ctx().copy_text(format!(
                            "Farwing trusted add {id} --key {key} --name \"{}\"",
                            device.name
                        ));
                        set_toast(&self.shared, &self.proxy, t().common.copied, false);
                    }
                },
            );
            let short = host.assistance.snapshot().connect_id;
            field(
                ui,
                width,
                text.short_number,
                |ui| {
                    if short.is_empty() {
                        ui.weak(t().common.none);
                    } else {
                        copy_chip(ui, &assist_components::grouped_id(&short), &short);
                    }
                },
                |_| {},
            );
            field(
                ui,
                width,
                text.lan,
                |ui| {
                    if self.local_ips.is_empty() {
                        ui.weak(t().common.none);
                    }
                    for ip in &self.local_ips {
                        copy_chip(ui, ip, ip);
                    }
                    let port = state
                        .listening_port
                        .map_or_else(|| self.prefs.host_port.clone(), |p| p.to_string());
                    let lan = if crate::transport::nat::settings::current().lan_discovery {
                        tr("局域网可发现", "Discoverable")
                    } else {
                        tr("局域网发现已关闭", "Discovery off")
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} {port} · {lan}", tr("直连端口", "Port")))
                                .small()
                                .color(MUTED),
                        )
                        .extend(),
                    );
                },
                |_| {},
            );
            field(
                ui,
                width,
                text.background_service,
                |ui| {
                    if installed {
                        cards::chip(ui, tr("已安装", "Installed"), GREEN);
                    } else {
                        cards::chip(ui, tr("未安装", "Not installed"), MUTED);
                    }
                },
                |ui| {
                    manage = ui
                        .add(controls::secondary(tr("管理服务", "Manage service")))
                        .clicked();
                },
            );
            let screen = self.tcc_perms.screen_recording;
            let (status, color) = match (screen, self.tcc_perms.accessibility) {
                (true, true) => (
                    tr(
                        "录屏 · 辅助功能已授权",
                        "Screen recording and accessibility allowed",
                    ),
                    GREEN,
                ),
                (false, true) => (tr("未授权录屏", "Screen recording required"), AMBER),
                (true, false) => (tr("未授权辅助功能", "Accessibility required"), AMBER),
                _ => (
                    tr(
                        "未授权录屏 · 辅助功能",
                        "Screen recording and accessibility required",
                    ),
                    AMBER,
                ),
            };
            field(
                ui,
                width,
                tr("系统权限", "Permissions"),
                |ui| {
                    cards::chip(ui, status, color);
                },
                |ui| {
                    if ui
                        .add(controls::secondary(tr("前往授权", "Permissions")))
                        .clicked()
                    {
                        permission_settings(!screen);
                    }
                },
            );
        });
        if manage {
            self.page = Page::Settings;
            self.settings_tab = SettingsTab::Service;
        }
        if toggle {
            if allowed {
                self.start_local_host();
            } else {
                self.stop_local_host();
            }
        }
    }

    pub(super) fn save_access(&self, host: &Handle, settings: Settings) {
        if settings == host.assistance.settings() {
            return;
        }
        match host.set_assistance(settings) {
            Ok(()) => self.rt.block_on(host.persist_settings()),
            Err(error) => self.report_save(Err(error)),
        }
    }

    pub(super) fn edit_access(&mut self, ui: &mut egui::Ui, settings: &mut Settings) {
        let text = &t().center;
        form_row(ui, text.guest_connection_method, "", |ui| {
            egui::ComboBox::from_id_salt("mode")
                .selected_text(settings.mode.label())
                .show_ui(ui, |ui| {
                    for mode in Mode::ALL {
                        ui.selectable_value(&mut settings.mode, mode, mode.label());
                    }
                });
        });
        if settings.mode.needs_password() {
            form_row(ui, text.access_code_type, "", |ui| {
                egui::ComboBox::from_id_salt("passwords")
                    .selected_text(settings.passwords.label())
                    .show_ui(ui, |ui| {
                        for choice in Passwords::ALL {
                            ui.add_enabled_ui(
                                !choice.custom() || !settings.custom_code.is_empty(),
                                |ui| {
                                    ui.selectable_value(
                                        &mut settings.passwords,
                                        choice,
                                        choice.label(),
                                    );
                                },
                            );
                        }
                    });
            });
            if settings.passwords.random() {
                form_row(ui, text.code_rotation, "", |ui| {
                    egui::ComboBox::from_id_salt("rotation")
                        .selected_text(settings.rotation.label())
                        .show_ui(ui, |ui| {
                            for r in Rotation::ALL {
                                ui.selectable_value(&mut settings.rotation, r, r.label());
                            }
                        });
                });
            }
            form_row(
                ui,
                tr("自定义访问码", "Custom access code"),
                tr("8–16 位字母和数字", "8–16 letters and digits"),
                |ui| {
                    if ui
                        .add_enabled(
                            Settings::valid_custom_code(&self.custom_code),
                            controls::secondary(tr("保存", "Save")),
                        )
                        .clicked()
                    {
                        settings.custom_code = std::mem::take(&mut self.custom_code);
                        settings.passwords = Passwords::Custom;
                        self.show_code = false;
                    }
                    ui.add(
                        singleline_input(&mut self.custom_code)
                            .password(true)
                            .desired_width(130.0),
                    );
                },
            );
        }
        ui.label(RichText::new(text.guests_can).color(MUTED));
        let mut grants = settings.grants();
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for &cap in Settings::OFFERED {
                let mut enabled = grants.iter().any(|c| c == cap);
                if ui
                    .checkbox(&mut enabled, crate::i18n::cap_label(cap))
                    .changed()
                {
                    changed = true;
                    if enabled {
                        grants.push(cap.into());
                    } else {
                        grants.retain(|c| c != cap);
                    }
                }
            }
        });
        if changed {
            settings.grants = Some(farwing_protocol::caps::normalize(&grants));
        }
    }

    fn trusted_section(&mut self, ui: &mut egui::Ui) {
        let text = &t().center;
        cards::section_heading(
            ui,
            text.trusted_devices,
            Some(self.trusted_devices.len()),
            |ui| {
                if ui
                    .add(controls::secondary(if self.add_trusted_open {
                        t().common.cancel
                    } else {
                        tr("添加设备", "Add device")
                    }))
                    .clicked()
                {
                    self.add_trusted_open = !self.add_trusted_open;
                }
            },
        );
        if self.add_trusted_open {
            cards::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                input(ui, &mut self.trust_device_id, text.device_id, false);
                input(
                    ui,
                    &mut self.trust_public_key,
                    tr("对方公钥", "Public key"),
                    false,
                );
                input(
                    ui,
                    &mut self.trust_name,
                    tr("备注名称（可选）", "Name (optional)"),
                    false,
                );
                if ui.button(tr("确认添加", "Add device")).clicked() {
                    let id = self.trust_device_id.split_whitespace().collect::<String>();
                    let key = self.trust_public_key.trim();
                    let name = self.trust_name.trim();
                    match direct::store::device_id_of(key) {
                        Some(expected) if expected == id => {
                            let dev = TrustedDevice {
                                device_id: id.clone(),
                                public_key: key.to_owned(),
                                name: if name.is_empty() {
                                    id.clone()
                                } else {
                                    name.to_owned()
                                },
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
                                    set_toast(
                                        &self.shared,
                                        &self.proxy,
                                        tr("已添加受信任主控设备", "Trusted controller added"),
                                        false,
                                    );
                                }
                                Err(err) => {
                                    set_toast(
                                        &self.shared,
                                        &self.proxy,
                                        format!("{} {err:#}", tr("保存失败", "Save failed")),
                                        true,
                                    );
                                }
                            }
                        }
                        Some(expected) => {
                            set_toast(
                                &self.shared,
                                &self.proxy,
                                format!(
                                    "{} {expected}",
                                    tr("公钥对应的设备 ID 应为", "Expected device ID for key")
                                ),
                                true,
                            );
                        }
                        None => {
                            set_toast(
                                &self.shared,
                                &self.proxy,
                                tr(
                                    "公钥格式无效（应为 Base64 Ed25519 公钥）",
                                    "Expected a Base64 Ed25519 public key",
                                ),
                                true,
                            );
                        }
                    }
                }
            });
        }
        if self.trusted_devices.is_empty() {
            empty(ui, text.no_trusted_devices);
        }
        let mut reload = false;
        for device in &self.trusted_devices {
            let id = &device.device_id;
            let open = self.editing_trusted.as_ref() == Some(id);
            let last = if device.last_seen > 0 {
                cards::when(device.last_seen)
            } else {
                text.never.into()
            };
            let detail = format!(
                "ID {} · {}",
                device_id_text(id),
                (text.trusted_since)(&cards::when(device.trusted_at), &last)
            );
            let paired = [(text.paired, GREEN)];
            let row = Row {
                title: &device.name,
                platform: farwing_protocol::Platform::Unknown,
                status: None,
                chips: if device.paired { &paired } else { &[] },
                grants: Some(&device.grants),
                detail: &detail,
                selected: open,
            };
            let mut edit = false;
            let mut remove = false;
            let mut edited_grants = None;
            ui.push_id(id, |ui| {
                let clicked = device_row(ui, &row, |ui| {
                    edit = ui.add(primary(text.permissions)).clicked();
                    remove = ui.add(controls::secondary(t().common.remove)).clicked();
                });
                if edit || clicked {
                    self.editing_trusted = (!open).then(|| id.clone());
                }
                if open {
                    cards::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut grants = device.grants.clone();
                        if cards::caps_editor(ui, id, &mut grants) {
                            edited_grants = Some(grants);
                            reload = true;
                        }
                    });
                }
            });
            if let Some(grants) = edited_grants {
                self.report_save(store::set_trusted_grants(id, grants).map(|_| ()));
            }
            if remove {
                self.report_save(store::remove_trusted(id).map(|_| ()));
                self.editing_trusted = None;
                reload = true;
            }
        }
        if reload {
            self.trusted_devices = store::trusted();
        }
    }
}
