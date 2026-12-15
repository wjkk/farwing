//! Editor for the current peer's persisted forwarding rules.
use super::*;
use port_mapping::{
    ProbeStatus, Protocol, Rule,
    service::{self, Command, Handle},
};
use viewer_transfer::bytes;

#[derive(Default)]
pub(super) struct PortsDrawer {
    editor: Option<Editor>,
}

struct Editor {
    rule: Rule,
    address: String,
    local: String,
    remote: String,
}

impl Editor {
    fn new(rule: Option<&Rule>) -> Self {
        let rule = rule.cloned().unwrap_or_else(|| Rule {
            id: service::new_id(),
            name: String::new(),
            protocol: Protocol::Tcp,
            local_addr: [127, 0, 0, 1].into(),
            local_port: 0,
            target: "127.0.0.1".into(),
            remote_port: 0,
            enabled: true,
        });
        let port = |value: u16| {
            if value == 0 {
                String::new()
            } else {
                value.to_string()
            }
        };
        Self {
            address: rule.local_addr.to_string(),
            local: port(rule.local_port),
            remote: port(rule.remote_port),
            rule,
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, handle: &Handle) -> Result<bool> {
        ui.horizontal_wrapped(|ui| {
            ui.label("名称");
            ui.add(egui::TextEdit::singleline(&mut self.rule.name).desired_width(140.0));
            ui.selectable_value(&mut self.rule.protocol, Protocol::Tcp, "TCP");
            ui.selectable_value(&mut self.rule.protocol, Protocol::Udp, "UDP");
            ui.checkbox(&mut self.rule.enabled, "启用");
        });
        ui.horizontal_wrapped(|ui| {
            for (label, host, port) in [
                ("本地监听", &mut self.address, &mut self.local),
                ("远端目标", &mut self.rule.target, &mut self.remote),
            ] {
                ui.label(label);
                ui.add(egui::TextEdit::singleline(host).desired_width(135.0));
                ui.add(
                    egui::TextEdit::singleline(port)
                        .desired_width(60.0)
                        .hint_text("端口"),
                );
            }
        });
        ui.horizontal(|ui| {
            if ui.button("保存规则").clicked() {
                let mut rule = self.rule.clone();
                rule.name = rule.name.trim().into();
                rule.target = rule.target.trim().into();
                rule.local_addr = self
                    .address
                    .trim()
                    .parse()
                    .context("请输入有效的本地 IP 地址")?;
                rule.local_port = self
                    .local
                    .trim()
                    .parse()
                    .context("本地端口须在 1 至 65535 之间")?;
                rule.remote_port = self
                    .remote
                    .trim()
                    .parse()
                    .context("远端端口须在 1 至 65535 之间")?;
                rule.validate()?;
                handle.send(Command::Save(rule))?;
                return Ok(true);
            }
            Ok(ui.button("取消").clicked())
        })
        .inner
    }
}

impl PortsDrawer {
    fn show(&mut self, ui: &mut egui::Ui, handle: &Handle) -> Result<()> {
        let snapshot = handle.snapshot();
        ui.horizontal(|ui| {
            if ui.button("添加规则").clicked() {
                self.editor = Some(Editor::new(None));
            }
            if !snapshot.connected {
                ui.label("等待端口转发通道连接…");
            }
        });
        if let Some(error) = snapshot.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(editor) = &mut self.editor
            && editor.show(ui, handle)?
        {
            self.editor = None;
        }
        for (rule, status) in snapshot.rules {
            ui.separator();
            ui.horizontal_wrapped(|ui| -> Result<()> {
                let mut enabled = rule.enabled;
                if ui.checkbox(&mut enabled, &rule.name).changed() {
                    handle.send(Command::Enable(rule.id, enabled))?;
                }
                let endpoint = std::net::SocketAddr::new(rule.local_addr, rule.local_port);
                ui.monospace(format!(
                    "{}  {endpoint} → {}:{}",
                    rule.protocol.label(),
                    rule.target,
                    rule.remote_port
                ));
                if ui.button("编辑").clicked() {
                    self.editor = Some(Editor::new(Some(&rule)));
                }
                if ui.button("删除").clicked() {
                    handle.send(Command::Delete(rule.id))?;
                    if self.editor.as_ref().is_some_and(|e| e.rule.id == rule.id) {
                        self.editor = None;
                    }
                }
                if rule.protocol == Protocol::Tcp
                    && ui
                        .add_enabled(
                            status.listening && !status.probing,
                            egui::Button::new(if status.probing {
                                "探测中…"
                            } else {
                                "探测"
                            }),
                        )
                        .clicked()
                {
                    handle.send(Command::Probe(rule.id))?;
                }
                Ok(())
            })
            .inner?;
            ui.horizontal_wrapped(|ui| {
                if status.listening {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, "监听中");
                } else {
                    ui.weak("已停止");
                }
                ui.label(format!(
                    "{} 个连接 · 发送 {} · 接收 {}",
                    status.connections,
                    bytes(status.total_sent),
                    bytes(status.total_received)
                ));
                match status.probe {
                    ProbeStatus::Reachable { millis, http } => {
                        let label = if http { "HTTP" } else { "TCP" };
                        ui.label(format!("{label} · {millis:.1} ms"));
                    }
                    ProbeStatus::Unreachable(error) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                    ProbeStatus::Unknown => {}
                }
                if let Some(error) = status.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
            });
        }
        Ok(())
    }
}

impl ActiveViewer {
    pub(super) fn ports_drawer(&mut self, ui: &mut egui::Ui) {
        let handle = lock_state(&self.state).ports.clone();
        if let Some(handle) = handle
            && let Err(error) = self.ports.show(ui, &handle)
        {
            self.set_hud_notice(error.to_string());
        }
    }
}
