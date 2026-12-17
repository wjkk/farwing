use super::*;
use crate::diagnostics::{bundle, logging};
use crate::features::stream_control::StreamQuality;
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum SettingsTab {
    #[default]
    Account,
    Language,
    Host,
    Controller,
    Network,
    Shortcuts,
    Service,
    Diagnostics,
    Logs,
    About,
}

impl SettingsTab {
    /// The navigation groups, titled in the current language.
    fn groups() -> [(&'static str, &'static [Self]); 4] {
        let text = &t().settings;
        [
            (text.group_general, &[Self::Account, Self::Language]),
            (
                text.group_remote,
                &[Self::Host, Self::Controller, Self::Network],
            ),
            (text.group_extensions, &[Self::Shortcuts]),
            (
                text.group_system,
                &[Self::Service, Self::Diagnostics, Self::Logs, Self::About],
            ),
        ]
    }

    fn label(self) -> &'static str {
        let text = &t().settings;
        match self {
            Self::Account => text.tab_account,
            Self::Language => text.tab_language,
            Self::Host => text.tab_host,
            Self::Controller => text.tab_controller,
            Self::Network => text.tab_network,
            Self::Shortcuts => text.tab_shortcuts,
            Self::Service => tr("后台服务与权限", "Service & permissions"),
            Self::Diagnostics => text.tab_diagnostics,
            Self::Logs => text.tab_logs,
            Self::About => text.tab_about,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Account => Icon::Friends,
            Self::Language => Icon::Settings,
            Self::Host => Icon::Monitor,
            Self::Controller => Icon::Assist,
            Self::Network => Icon::Refresh,
            Self::Shortcuts => Icon::Keyboard,
            Self::Service => Icon::Settings,
            Self::Diagnostics => Icon::Diagnostics,
            Self::Logs => Icon::Logs,
            Self::About => Icon::Info,
        }
    }
}

impl MacGuiApp {
    pub(super) fn draw_settings(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let nav = egui::Rect::from_min_size(full.min, vec2(200.0, full.height()));
        let content =
            egui::Rect::from_min_max(egui::pos2(nav.right() + 29.0, full.top()), full.max);
        ui.painter()
            .vline(nav.right() + 14.0, full.y_range(), Stroke::new(1.0, LINE));
        let current = self.settings_tab;
        let mut chosen = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("settings-nav")
                .max_rect(nav)
                .layout(egui::Layout::top_down(Align::Min)),
            |ui| {
                ui.label(
                    RichText::new(t().common.settings)
                        .size(theme::TITLE)
                        .strong(),
                );
                ui.add_space(14.0);
                controls::page_scroll("settings-navigation").show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (group, tabs) in SettingsTab::groups() {
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(RichText::new(group).size(theme::TINY).color(MUTED));
                        });
                        for tab in tabs {
                            if nav_item(ui, tab.icon(), tab.label(), None, false, current == *tab) {
                                chosen = Some(*tab);
                            }
                        }
                        ui.add_space(10.0);
                    }
                });
            },
        );
        if let Some(tab) = chosen
            && tab != current
        {
            self.settings_tab = tab;
            self.custom_code.clear();
        }
        let tab = self.settings_tab;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("settings-content", tab))
                .max_rect(content)
                .layout(egui::Layout::top_down(Align::Min)),
            |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(theme::CONTROL_HEIGHT);
                    ui.label(RichText::new(tab.label()).size(theme::TITLE).strong());
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| match tab {
                        SettingsTab::Diagnostics => self.diagnostic_export_button(ui),
                        SettingsTab::Logs => {
                            self.log_folder_button(ui);
                            self.diagnostic_export_button(ui);
                        }
                        _ => {}
                    });
                });
                ui.add_space(14.0);
                let before = self.prefs.clone();
                controls::page_scroll(("settings", tab)).show(ui, |ui| match tab {
                    SettingsTab::Account => self.account_settings(ui),
                    SettingsTab::Language => self.language_settings(ui),
                    SettingsTab::Controller => self.controller_settings(ui),
                    SettingsTab::Host => {
                        self.network_settings(ui);
                        section(ui, tr("访问默认权限", "Default access"));
                        if let Some(host) = self.host_handle() {
                            let mut settings = host.assistance.settings();
                            form_row(ui, t().center.connect_with_code, "", |ui| {
                                controls::service_switch(ui, &mut settings.enabled);
                            });
                            if settings.enabled && settings.code.is_empty() {
                                settings.refresh_code();
                            }
                            self.edit_access(ui, &mut settings);
                            self.save_access(&host, settings);
                            if let Some(error) = host.status().settings_error {
                                cards::banner(ui, &error, cards::Tone::Warning);
                            }
                        }
                        self.permissions(ui);
                    }
                    SettingsTab::Network => self.network_settings(ui),
                    SettingsTab::Shortcuts => self.shortcuts(ui),
                    SettingsTab::Service => {
                        self.service_settings(ui);
                        self.permissions(ui);
                    }
                    SettingsTab::Diagnostics => {
                        self.export_status(ui);
                        self.diagnostics(ui);
                    }
                    SettingsTab::Logs => {
                        self.export_status(ui);
                        section(ui, tr("日志目录", "Log folder"));
                        if let Some(logs) = logging::snapshot() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(logs.file.display().to_string()).monospace(),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                        if let Some(st) = &self.service_status {
                            cards::section_heading(ui, "LaunchAgent", None, |ui| {
                                if ui.button(tr("在访达中显示", "Show in Finder")).clicked()
                                    && let Some(path) = st.stdout_log.parent()
                                {
                                    if let Err(err) = std::fs::create_dir_all(path)
                                        .and_then(|_| Command::new("open").arg(path).spawn())
                                    {
                                        set_toast(&self.shared, &self.proxy, err.to_string(), true);
                                    }
                                }
                            });
                            for path in [&st.stdout_log, &st.stderr_log] {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(path.display().to_string()).monospace(),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            }
                        }
                    }
                    SettingsTab::About => self.about(ui),
                });
                if before != self.prefs {
                    self.prefs.save();
                }
            },
        );
        ui.allocate_rect(full, Sense::hover());
    }

    fn account_settings(&mut self, ui: &mut egui::Ui) {
        let text = &t().settings;
        section(ui, text.section_account);
        let account = self
            .account
            .as_ref()
            .map_or(t().common.signed_out, |(_, name)| name.as_str())
            .to_owned();
        form_row(ui, &account, "", |ui| {
            if self.account.is_some() {
                if ui.add(controls::secondary(t().common.sign_out)).clicked() {
                    self.logout();
                }
            } else if ui
                .add(primary(if self.server_config.is_none() {
                    tr("设置服务器并登录", "Set up and sign in")
                } else {
                    t().common.sign_in
                }))
                .clicked()
            {
                self.server_dialog = true;
            }
        });
        section(ui, text.section_server);
        let server = self
            .server_config
            .as_ref()
            .map_or(text.not_set, |s| s.origin());
        form_row(ui, server, "", |ui| {
            if ui.add(controls::secondary(text.set_server)).clicked() {
                self.server_dialog = true;
            }
        });
        section(ui, text.section_this_device);
        if let Some(device) = &self.local_device {
            form_row(
                ui,
                &device.name,
                &format!(
                    "ID {}",
                    crate::account::api::device_id_text(&device.identity.device_id)
                ),
                |ui| {
                    if ui.add(controls::secondary(text.device_details)).clicked() {
                        self.page = Page::ThisDevice;
                    }
                },
            );
        }
    }

    fn language_settings(&mut self, ui: &mut egui::Ui) {
        let mut choice = self.language;
        form_row(ui, t().settings.interface_language, "", |ui| {
            let choices = [
                (Choice::System, t().settings.language_system),
                (Choice::ZhCn, "简体中文"),
                (Choice::En, "English"),
            ];
            egui::ComboBox::from_id_salt("language")
                .width(170.0)
                .selected_text(choices.iter().find(|(c, _)| *c == choice).unwrap().1)
                .show_ui(ui, |ui| {
                    for (c, label) in choices {
                        ui.selectable_value(&mut choice, c, label);
                    }
                });
        });
        if choice != self.language {
            match i18n::choose(choice) {
                Ok(()) => {
                    self.language = choice;
                    self.sync_tray();
                    if let Some(win) = &self.window {
                        win.set_title(&(t().app.window_title)(crate::APP_NAME));
                        win.request_redraw();
                    }
                }
                Err(error) => self.report_save(Err(error)),
            }
        }
    }

    fn controller_settings(&mut self, ui: &mut egui::Ui) {
        section(ui, tr("默认观看设置", "Viewer defaults"));
        let auto = tr("自动", "Auto");
        for (label, value, options) in [
            (
                tr("默认编解码", "Codec"),
                &mut self.prefs.default_codec,
                &[("auto", auto), ("h264", "H.264"), ("h265", "H.265")][..],
            ),
            (
                tr("默认画质", "Quality"),
                &mut self.prefs.default_quality,
                &[
                    ("auto", auto),
                    ("fast", tr("流畅", "Fast")),
                    ("clear", tr("高清", "Clear")),
                    ("high", tr("超清", "High")),
                    ("original", tr("原画", "Original")),
                ][..],
            ),
        ] {
            form_row(ui, label, "", |ui| {
                let selected = options
                    .iter()
                    .find(|(k, _)| *k == value)
                    .map_or(auto, |(_, v)| *v);
                egui::ComboBox::from_id_salt(label)
                    .width(140.0)
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for &(key, name) in options {
                            ui.selectable_value(value, key.into(), name);
                        }
                    });
            });
        }
        for (label, value) in [
            (
                tr("交换 Cmd / Ctrl（Windows）", "Swap Cmd / Ctrl (Windows)"),
                &mut self.prefs.default_swap_cmd_ctrl,
            ),
            (
                tr("反转滚轮", "Invert scroll"),
                &mut self.prefs.default_invert_scroll,
            ),
            (
                tr("相对鼠标", "Relative mouse"),
                &mut self.prefs.default_relative_mouse,
            ),
            (
                tr("关闭窗口时最小化到菜单栏", "Keep in menu bar on close"),
                &mut self.prefs.minimize_to_tray,
            ),
        ] {
            form_row(ui, label, "", |ui| {
                controls::switch(ui, value);
            });
        }
        section(ui, tr("Windows 自动解锁", "Windows auto-unlock"));
        input(
            ui,
            &mut self.prefs.direct_address,
            t().center.target_hint,
            false,
        );
        self.unlock_editor(ui);
    }

    fn shortcuts(&self, ui: &mut egui::Ui) {
        section(ui, tr("观看窗口", "Viewer window"));
        form_row(ui, tr("切换全屏", "Toggle full screen"), "", |ui| {
            ui.monospace("Ctrl + Cmd + F");
        });
        section(
            ui,
            tr("远程键盘映射（Windows）", "Remote keyboard (Windows)"),
        );
        let modifier = if self.prefs.default_swap_cmd_ctrl {
            "Cmd"
        } else {
            "Ctrl"
        };
        for (key, label) in [
            ("C", tr("复制", "Copy")),
            ("V", tr("粘贴", "Paste")),
            ("X", tr("剪切", "Cut")),
            ("A", tr("全选", "Select all")),
            ("Z", tr("撤销", "Undo")),
        ] {
            form_row(ui, label, "", |ui| {
                ui.monospace(format!("{modifier} + {key}"));
            });
        }
    }

    fn network_settings(&mut self, ui: &mut egui::Ui) {
        section(ui, tr("直连", "Direct connections"));
        ui.add_enabled_ui(self.host_cancel.is_none(), |ui| {
            form_row(ui, tr("直连端口", "Direct port"), "1024–65000", |ui| {
                ui.add(singleline_input(&mut self.prefs.host_port).desired_width(90.0));
            });
            form_row(ui, tr("无服务器模式", "Direct only"), "", |ui| {
                if controls::switch(ui, &mut self.prefs.host_serverless).changed() {
                    self.idle_host = None;
                    self.custom_code.clear();
                }
            });
        });
        let mut nat = crate::transport::nat::settings::current();
        form_row(
            ui,
            tr("局域网发现", "LAN discovery"),
            tr("允许附近设备发现本机", "Let nearby devices find this Mac"),
            |ui| {
                if controls::switch(ui, &mut nat.lan_discovery).changed() {
                    self.report_save(crate::transport::nat::settings::save(nat));
                }
            },
        );
    }

    fn permissions(&mut self, ui: &mut egui::Ui) {
        cards::section_heading(ui, tr("系统权限", "System permissions"), None, |ui| {
            if glyph(ui, Icon::Refresh, t().common.refresh, MUTED).clicked() {
                self.tcc_perms = tcc::preflight();
            }
        });
        for (screen, label, granted) in [
            (
                true,
                tr("录屏与系统录音", "Screen and system audio"),
                self.tcc_perms.screen_recording,
            ),
            (
                false,
                tr("辅助功能", "Accessibility"),
                self.tcc_perms.accessibility,
            ),
        ] {
            form_row(
                ui,
                label,
                if granted {
                    tr("已授权", "Allowed")
                } else {
                    tr("未授权", "Not granted")
                },
                |ui| {
                    if ui.button(tr("系统设置", "Settings")).clicked() {
                        gui_host::permission_settings(screen);
                    }
                    if !granted && ui.add(primary(tr("请求授权", "Request"))).clicked() {
                        if screen {
                            tcc::request_screen_recording();
                        } else {
                            tcc::request_accessibility();
                        }
                        self.tcc_perms = tcc::preflight();
                    }
                },
            );
        }
    }

    fn service_settings(&mut self, ui: &mut egui::Ui) {
        let running = self
            .service_status
            .as_ref()
            .is_some_and(|s| s.loaded && s.pid.is_some());
        let installed = self.service_status.as_ref().is_some_and(|s| s.installed);
        cards::section_heading(ui, "LaunchAgent", None, |ui| {
            if glyph(ui, Icon::Refresh, t().common.refresh, MUTED).clicked() {
                self.service_status = service::status().ok();
            }
        });
        if let Some(st) = &self.service_status {
            let state = if !installed {
                tr("未安装", "Not installed")
            } else {
                st.state.as_deref().unwrap_or("stopped")
            };
            form_row(ui, &st.label, &st.plist_path.display().to_string(), |ui| {
                if let Some(pid) = st.pid {
                    ui.weak(format!("PID {pid}"));
                }
                cards::chip(ui, state, if running { GREEN } else { MUTED });
            });
        }
        form_row(ui, tr("无服务器模式", "Direct only"), "", |ui| {
            controls::switch(ui, &mut self.prefs.service_serverless);
        });
        form_row(
            ui,
            tr("直连端口", "Direct port"),
            tr("安装时应用", "Applied at installation"),
            |ui| {
                ui.add(singleline_input(&mut self.prefs.service_port).desired_width(90.0));
            },
        );
        ui.horizontal_wrapped(|ui| {
            let mut result = None;
            if ui
                .add(primary(tr("安装并启动", "Install and start")))
                .clicked()
            {
                result = Some(service::resolve_binary(None).and_then(|binary| {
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
                }));
            }
            if ui
                .add_enabled(
                    installed,
                    controls::secondary(if running {
                        tr("重启", "Restart")
                    } else {
                        tr("启动", "Start")
                    }),
                )
                .clicked()
            {
                result = Some(service::start());
            }
            if ui
                .add_enabled(installed, controls::secondary(tr("停止", "Stop")))
                .clicked()
            {
                result = Some(service::stop().and_then(|_| service::status()));
            }
            if ui
                .add_enabled(installed, controls::secondary(tr("卸载", "Uninstall")))
                .clicked()
            {
                result = Some(service::uninstall().and_then(|_| service::status()));
            }
            match result {
                Some(Ok(status)) => {
                    self.service_status = Some(status);
                    set_toast(
                        &self.shared,
                        &self.proxy,
                        tr("已更新后台服务", "Service updated"),
                        false,
                    );
                }
                Some(Err(err)) => set_toast(&self.shared, &self.proxy, format!("{err:#}"), true),
                None => {}
            }
        });
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui) {
        let (running, output, server) = {
            let s = lock_shared(&self.shared);
            (
                s.diag_running,
                s.diag_output.clone(),
                s.server_probe_output.clone(),
            )
        };
        section(ui, tr("硬件探测", "Hardware"));
        form_row(ui, "VideoToolbox", "H.264 / HEVC · NetEq", |ui| {
            if ui
                .add_enabled(
                    !running,
                    controls::secondary(tr("运行硬件自检", "Run hardware probe")),
                )
                .clicked()
            {
                self.run_hardware_diag();
            }
        });
        if let Some(report) = output {
            ui.add(
                egui::Label::new(RichText::new(report).monospace())
                    .wrap()
                    .selectable(true),
            );
        }
        let host = lock_shared(&self.shared).host.clone();
        if host.running {
            form_row(
                ui,
                tr(host.mode_label.0, host.mode_label.1),
                &host.codecs_label,
                |_| {},
            );
        }
        section(ui, t().settings.section_server);
        form_row(
            ui,
            tr("证书与协议", "Certificate and protocol"),
            &self.server_addr_input.clone(),
            |ui| {
                if ui.button(tr("探测服务器", "Probe server")).clicked() {
                    if self.server_addr_input.trim().is_empty() {
                        self.server_dialog = true;
                    } else {
                        self.probe_server();
                    }
                }
            },
        );
        if let Some(output) = server {
            ui.label(output);
        }
    }

    fn log_folder_button(&self, ui: &mut egui::Ui) {
        if ui
            .add(controls::secondary(tr("打开日志目录", "Open log folder")))
            .clicked()
            && let Err(error) = logging::open_directory()
        {
            set_toast(&self.shared, &self.proxy, format!("{error:#}"), true);
        }
    }

    fn about(&self, ui: &mut egui::Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.0), Sense::hover());
        branding::paint_logo(
            ui.painter(),
            row.left(),
            row.center().y,
            theme::LOGO_LOGIN,
            TEXT,
        );
        let version = format!(
            "v{} · macOS / {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH
        );
        form_row(ui, &version, "", |ui| {
            if ui
                .add_enabled(
                    self.server_config.is_some(),
                    primary(tr("检查更新", "Check for updates")),
                )
                .on_disabled_hover_text(t().center.status_no_server)
                .clicked()
                && let Some(server) = &self.server_config
            {
                self.check_updates(server.clone());
            }
            if ui.link(tr("复制版本", "Copy version")).clicked() {
                ui.ctx().copy_text(format!("Farwing {version}"));
            }
        });
        section(ui, tr("开源许可", "License"));
        ui.label(tr(
            "Farwing 按 GNU Affero 通用公共许可证第 3 版（AGPL-3.0-only）发布。",
            "Farwing is licensed under the GNU Affero General Public License v3.0 (AGPL-3.0-only).",
        ));
    }

    fn diagnostic_export_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.export.is_none(),
                controls::secondary(t().settings.export_diagnostics),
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
    }

    fn export_status(&mut self, ui: &mut egui::Ui) {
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
                    theme::RED,
                    format!(
                        "{} · {error}",
                        tr("无法导出诊断包", "Diagnostic export unavailable")
                    ),
                );
            }
            None => {}
        }
    }

    pub(super) fn check_updates(&self, server: ServerConfig) {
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

    pub(super) fn server_modal(&mut self, ctx: &egui::Context) {
        let (busy, output, sha) = {
            let state = lock_shared(&self.shared);
            (
                state.server_busy,
                state.server_probe_output.clone(),
                state.server_probe_sha256.clone(),
            )
        };
        let mut close = false;
        let response = egui::Modal::new("server-login".into())
            .frame(dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(theme::MESSAGE_DIALOG_WIDTH);
                close = controls::dialog_header(
                    ui,
                    t().settings.tab_account,
                    controls::DialogIcon::Info,
                    true,
                );
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() - 150.0)
                    .show(ui, |ui| {
                        self.feedback(ui);
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.label(tr("服务器地址", "Server address"));
                            let changed = input(
                                ui,
                                &mut self.server_addr_input,
                                "farwing.example.com:8443",
                                false,
                            )
                            .changed();
                            if changed {
                                let mut state = lock_shared(&self.shared);
                                state.server_probe_output = None;
                                state.server_probe_sha256 = None;
                            }
                            input(
                                ui,
                                &mut self.server_pin_input,
                                tr("SHA-256 证书指纹（可选）", "SHA-256 fingerprint (optional)"),
                                false,
                            );
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(controls::secondary(tr("测试连接", "Test connection")))
                                    .clicked()
                                {
                                    self.probe_server();
                                }
                                if ui
                                    .add(controls::secondary(tr("保存服务器", "Save server")))
                                    .clicked()
                                {
                                    self.save_server(false);
                                }
                            });
                            if !changed {
                                if let Some(report) = output {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(report).small().color(MUTED),
                                        )
                                        .wrap(),
                                    );
                                }
                                if let Some(pin) = sha {
                                    ui.add(
                                        egui::Label::new(RichText::new(&pin).monospace())
                                            .wrap()
                                            .selectable(true),
                                    );
                                    if ui
                                        .link(tr("采用探测到的指纹", "Use detected fingerprint"))
                                        .clicked()
                                    {
                                        self.server_pin_input = pin;
                                    }
                                }
                            }
                            ui.separator();
                            ui.horizontal(|ui| {
                                cards::avatar(ui, &self.login_username, &self.login_username, 28.0);
                                input(
                                    ui,
                                    &mut self.login_username,
                                    tr("用户名", "Username"),
                                    false,
                                );
                            });
                            input(ui, &mut self.login_password, tr("密码", "Password"), true);
                            let (save, cancel) = controls::dialog_actions(
                                ui,
                                Some(controls::DialogAction::new(tr(
                                    "保存并登录",
                                    "Save and sign in",
                                ))),
                                Some(t().common.cancel),
                            );
                            if save {
                                self.save_server(true);
                            }
                            close |= cancel;
                        });
                        if busy {
                            ui.spinner();
                        }
                    });
            });
        if close || response.should_close() {
            self.server_dialog = false;
            self.login_password.clear();
        }
    }

    pub(super) fn save_server(&mut self, sign_in: bool) {
        let pin = self.server_pin_input.trim();
        let config = ServerConfig::new(
            self.server_addr_input.trim(),
            (!pin.is_empty()).then_some(pin),
            None,
        );
        let credentials = sign_in
            .then(|| {
                Credentials::new(
                    &self.login_username,
                    std::mem::take(&mut self.login_password),
                )
            })
            .transpose();
        let shared = self.shared.clone();
        let proxy = self.proxy.clone();
        lock_shared(&shared).server_busy = true;
        self.rt.spawn(async move {
            let result: Result<String> = async {
                let config = config?;
                let credentials = credentials?;
                let warning = crate::account::server::save_checked(&config).await?;
                lock_shared(&shared).saved_server = Some(config);
                let saved = if let Some(creds) = credentials {
                    login::login_with_progress(creds, |_| {}).await?;
                    tr("已登录", "Signed in")
                } else {
                    tr("服务器配置已保存", "Server saved")
                };
                Ok(warning.map_or_else(|| saved.to_owned(), |w| format!("{saved} · {w}")))
            }
            .await;
            lock_shared(&shared).server_busy = false;
            match result {
                Ok(message) => set_toast(&shared, &proxy, message, false),
                Err(err) => set_toast(&shared, &proxy, format!("{err:#}"), true),
            }
        });
    }

    pub(super) fn logout(&self) {
        if lock_shared(&self.shared).server_busy {
            return;
        }
        lock_shared(&self.shared).server_busy = true;
        let shared = Arc::clone(&self.shared);
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let res = async {
                let client = AuthenticatedClient::from_saved_session()?;
                let outcome = client.logout().await;
                if let Some(err) = outcome.local_error {
                    bail!(
                        "{} {err}",
                        tr("本地凭据删除失败", "Failed to remove local credentials")
                    );
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            lock_shared(&shared).server_busy = false;
            match res {
                Ok(()) => set_toast(&shared, &proxy, tr("已退出登录", "Signed out"), false),
                Err(err) => set_toast(&shared, &proxy, format!("{err:#}"), true),
            }
        });
    }

    pub(super) fn probe_server(&self) {
        if lock_shared(&self.shared).server_busy {
            return;
        }
        lock_shared(&self.shared).server_probe_sha256 = None;
        let addr = self.server_addr_input.trim().to_owned();
        if addr.is_empty() {
            set_toast(
                &self.shared,
                &self.proxy,
                tr("请先填写服务器地址", "Enter a server address"),
                true,
            );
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
                            "{} {} ({} v{}..=v{})\n{} {}",
                            info.server.name,
                            info.server.version,
                            info.protocol.name,
                            info.protocol.min,
                            info.protocol.max,
                            tr("系统信任", "System trust"),
                            if probe.trusted_by_system {
                                tr("是", "Yes")
                            } else {
                                tr(
                                    "否（建议点下方填充指纹后保存）",
                                    "No (review and save the fingerprint below)",
                                )
                            }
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
                        s.server_probe_output =
                            Some(format!("{} {err:#}", tr("探测失败", "Probe failed")));
                    }
                }
                let _ = proxy.send_event(ViewerEvent::Wake);
            });
        }
    }
}
