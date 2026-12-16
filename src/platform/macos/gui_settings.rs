use super::*;
use crate::diagnostics::bundle;
use crate::features::{host, stream_control::StreamQuality};
use crate::i18n::{self, Choice};
use crate::media::CodecPreference;
use std::sync::mpsc::TryRecvError;

impl GuiPrefs {
    pub(super) fn viewer_defaults(&self) -> ViewerDefaults {
        ViewerDefaults {
            swap_cmd_ctrl: self.default_swap_cmd_ctrl,
            invert_scroll: self.default_invert_scroll,
            relative_mouse: self.default_relative_mouse,
            codec: match self.default_codec.as_str() {
                "h264" => CodecPreference::PreferH264,
                "h265" => CodecPreference::PreferH265,
                _ => CodecPreference::Auto,
            },
            quality: match self.default_quality.as_str() {
                "fast" => StreamQuality::Fast,
                "clear" => StreamQuality::Clear,
                "high" => StreamQuality::High,
                "original" => StreamQuality::Original,
                _ => StreamQuality::Auto,
            },
        }
    }
}

impl MacGuiApp {
    pub(super) fn draw_diagnostics(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("记录与诊断", "Records & Diag"));
        ui.add_space(14.0);
        card_frame().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("连接记录", "Connection records"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.record_search)
                        .hint_text(tr("搜索记录", "Search records"))
                        .desired_width(180.0),
                );
                if ui.button(tr("清空记录", "Clear records")).clicked() {
                    let empty = ConnectionRecordStore::default();
                    match empty.save() {
                        Ok(()) => self.records = empty,
                        Err(err) => self.report_save(Err(err)),
                    }
                }
            });
            let query = self.record_search.trim().to_lowercase();
            egui::ScrollArea::both()
                .max_height(210.0)
                .id_salt("records")
                .show(ui, |ui| {
                    egui::Grid::new("records_grid")
                        .striped(true)
                        .show(ui, |ui| {
                            for heading in [
                                tr("时间", "Time"),
                                tr("目标", "Target"),
                                tr("主机", "Host"),
                                tr("模式", "Mode"),
                                tr("认证", "Auth"),
                                tr("结果", "Outcome"),
                            ] {
                                ui.strong(heading);
                            }
                            ui.end_row();
                            for row in &self.records.0 {
                                let time = chrono::DateTime::from_timestamp(row.timestamp, 0)
                                    .map(|dt| {
                                        dt.with_timezone(&chrono::Local)
                                            .format("%Y-%m-%d %H:%M:%S")
                                            .to_string()
                                    })
                                    .unwrap_or_default();
                                let fields = [
                                    time.as_str(),
                                    &row.target_label,
                                    &row.host_name,
                                    record_label(&row.mode),
                                    record_label(&row.auth_mode),
                                    record_label(&row.outcome),
                                ];
                                if !query.is_empty()
                                    && !fields.iter().any(|f| f.to_lowercase().contains(&query))
                                {
                                    continue;
                                }
                                for field in fields {
                                    ui.label(field);
                                }
                                ui.end_row();
                            }
                        });
                });
        });
        ui.add_space(14.0);
        card_frame().show(ui, |ui| self.draw_export(ui));
        ui.add_space(14.0);
        self.draw_server_diag_tab(ui);
    }

    fn draw_export(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.export.is_none(),
                egui::Button::new(tr("一键导出诊断包 (ZIP)", "Export diagnostics (ZIP)")),
            )
            .clicked()
        {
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
            let ctx = ui.ctx().clone();
            match bundle::Task::start(input, move || ctx.request_repaint()) {
                Ok(task) => self.export = Some(task),
                Err(err) => self.export_result = Some(Err(format!("{err:#}"))),
            }
        }
        if let Some(task) = &self.export {
            let result = match task.receiver.try_recv() {
                Ok(result) => result.map(|saved| saved.path.clone()),
                Err(TryRecvError::Disconnected) => {
                    Err(i18n::t().session.diag_export_crashed.into())
                }
                Err(TryRecvError::Empty) => {
                    let progress = task.progress();
                    ui.add(egui::ProgressBar::new(progress.fraction()).text(progress.stage));
                    return;
                }
            };
            self.export = None;
            self.export_result = Some(result);
        }
        match &self.export_result {
            Some(Ok(path)) => {
                ui.label(path.display().to_string());
                if ui
                    .button(tr("在 Finder 中显示", "Show in Finder"))
                    .clicked()
                    && let Err(error) = Command::new("open").arg("-R").arg(path).spawn()
                {
                    set_toast(&self.shared, &self.proxy, error.to_string(), true);
                }
            }
            Some(Err(error)) => {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!(
                        "{} · {error}",
                        tr("无法导出诊断包", "Diagnostic export unavailable")
                    ),
                );
            }
            None => {}
        }
    }

    pub(super) fn draw_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("设置", "Settings"));
        ui.add_space(14.0);
        let previous = self.prefs.clone();
        card_frame().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("语言", "Language"));
                let mut choice = self.language;
                ui.selectable_value(&mut choice, Choice::System, tr("跟随系统", "System"));
                ui.selectable_value(&mut choice, Choice::ZhCn, "简体中文");
                ui.selectable_value(&mut choice, Choice::En, "English");
                if choice != self.language {
                    match i18n::choose(choice) {
                        Ok(()) => {
                            self.language = choice;
                            self.sync_tray();
                            if let Some(win) = &self.window {
                                win.request_redraw();
                            }
                        }
                        Err(err) => self.report_save(Err(err)),
                    }
                }
            });
            ui.checkbox(
                &mut self.prefs.minimize_to_tray,
                tr(
                    "关闭窗口时最小化到菜单栏",
                    "Keep in menu bar when closing the window",
                ),
            );
        });
        ui.add_space(14.0);
        card_frame().show(ui, |ui| {
            ui.strong(tr("默认主控偏好", "Viewer defaults"));
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut self.prefs.default_swap_cmd_ctrl,
                    tr("交换 Cmd / Ctrl（Windows）", "Swap Cmd / Ctrl (Windows)"),
                );
                ui.checkbox(
                    &mut self.prefs.default_invert_scroll,
                    tr("反向滚动", "Invert scroll"),
                );
                ui.checkbox(
                    &mut self.prefs.default_relative_mouse,
                    tr("相对鼠标", "Relative mouse"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("编码", "Codec"));
                for (value, label) in [
                    ("auto", tr("自动", "Auto")),
                    ("h264", "H.264"),
                    ("h265", "H.265"),
                ] {
                    ui.selectable_value(&mut self.prefs.default_codec, value.into(), label);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("画质", "Quality"));
                for (value, label) in [
                    ("auto", tr("自动", "Auto")),
                    ("fast", tr("流畅", "Fast")),
                    ("clear", tr("高清", "Clear")),
                    ("high", tr("超清", "High")),
                    ("original", tr("原画", "Original")),
                ] {
                    ui.selectable_value(&mut self.prefs.default_quality, value.into(), label);
                }
            });
        });
        if previous != self.prefs {
            self.prefs.save();
        }
        ui.add_space(14.0);
        card_frame().show(ui, |ui| self.draw_access_defaults(ui));
        ui.add_space(14.0);
        card_frame().show(ui, |ui| {
            ui.strong(tr("关于 Farwing", "About Farwing"));
            let version = format!(
                "Farwing v{} · macOS / {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::ARCH
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(&version);
                if ui.link(tr("复制版本信息", "Copy version info")).clicked() {
                    ui.ctx().copy_text(version);
                    set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("已复制版本信息", "Version info copied"),
                        false,
                    );
                }
                if self.logged_in
                    && let Some(server) = &self.server_config
                    && ui.button(tr("检查更新", "Check for updates")).clicked()
                {
                    self.check_updates(server.clone());
                }
            });
        });
    }

    fn check_updates(&self, server: ServerConfig) {
        let proxy = self.proxy.clone();
        let shared = self.shared.clone();
        self.rt.spawn(async move {
            let result: Result<String> = async {
                let Some(info) = ServerApi::new(&server)?.latest_release("stable").await? else {
                    return Ok(tr("服务器暂无发布版本", "No release on this server").into());
                };
                let latest = semver::Version::parse(info.version.trim_start_matches('v'))?;
                let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
                if latest.cmp_precedence(&current).is_gt() {
                    Ok(format!("{} v{latest}", tr("有新版本", "Update available")))
                } else {
                    Ok(tr("已是最新版本", "Up to date").into())
                }
            }
            .await;
            match result {
                Ok(message) => set_toast(&shared, &proxy, message, false),
                Err(err) => set_toast(&shared, &proxy, format!("{err:#}"), true),
            }
        });
    }

    fn draw_access_defaults(&mut self, ui: &mut egui::Ui) {
        ui.strong(tr("本机访问策略", "Host access defaults"));
        let running = lock_shared(&self.shared).host_handle.clone();
        let handle = if let Some(handle) = running {
            handle
        } else if self.host_cancel.is_some() {
            ui.spinner();
            return;
        } else if let Some(device) = &self.local_device {
            self.idle_host
                .get_or_insert_with(|| {
                    if !self.prefs.host_serverless
                        && let Some(account) = saved_account(self.server_config.as_ref())
                    {
                        host::Handle::load(&account, &device.identity.device_id)
                    } else {
                        host::Handle::load_guest(&device.identity.client_id)
                    }
                })
                .clone()
        } else {
            ui.label(tr("无法读取本机身份", "Device identity unavailable"));
            return;
        };
        let mut access = handle.assistance.settings();
        let before = access.enabled;
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(
                &mut access.enabled,
                false,
                tr("仅信任密钥", "Trusted keys only"),
            );
            ui.radio_value(
                &mut access.enabled,
                true,
                tr("允许访问码", "Allow access code"),
            );
            ui.weak(format!(
                "{} {}",
                tr("信任设备", "Trusted devices"),
                self.trusted_devices.len()
            ));
        });
        if before != access.enabled {
            if access.enabled {
                access.mode = host::assist::Mode::Password;
                if access.passwords.random() {
                    access.refresh_code();
                }
            }
            match handle.set_assistance(access.clone()) {
                Ok(()) => self.rt.block_on(handle.persist_settings()),
                Err(err) => self.report_save(Err(err)),
            }
            access = handle.assistance.settings();
        }
        if let Some(error) = handle.status().settings_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if access.enabled {
            ui.horizontal_wrapped(|ui| {
                ui.label(access.mode.label());
                if access.passwords.random()
                    && access.mode.needs_password()
                    && ui
                        .button(tr("复制临时访问码", "Copy temporary code"))
                        .clicked()
                {
                    ui.ctx().copy_text(access.code.clone());
                    set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("已复制访问码", "Access code copied"),
                        false,
                    );
                }
            });
        }
        let grants = access
            .grants()
            .iter()
            .map(|cap| i18n::cap_label(cap))
            .collect::<Vec<_>>();
        ui.label(format!(
            "{} · {}",
            tr("访客默认权限", "Default guest grants"),
            grants.join(", ")
        ));
    }
}

fn record_label(value: &str) -> &str {
    match value {
        "direct" => tr("直连", "Direct"),
        "server" => tr("服务器", "Server"),
        "key" => tr("密钥", "Key"),
        "code" => tr("访问码", "Code"),
        "ask" => tr("本机确认", "Approval"),
        "account" => tr("账号", "Account"),
        "connected" => tr("已连接", "Connected"),
        "launched" => tr("已发起", "Launched"),
        "failed" => tr("失败", "Failed"),
        "cancelled" => tr("已取消", "Cancelled"),
        _ => value,
    }
}
