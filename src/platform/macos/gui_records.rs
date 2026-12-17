//! Server records use the same cards as application/app/view/records.rs.
use super::*;
use cards::Tone;
use farwing_protocol::api::{AccountEvent, ConnectionRecord, RecordOutcome, RecordParty};
use std::sync::mpsc;
use theme::RED;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RecordsTab {
    #[default]
    Connections,
    Events,
}

#[derive(Default)]
pub(super) struct RecordsUi {
    tab: RecordsTab,
    pub(super) connections: Option<Vec<ConnectionRecord>>,
    pub(super) events: Option<Vec<AccountEvent>>,
    pub(super) more_connections: bool,
    pub(super) more_events: bool,
    pub(super) pending: Option<mpsc::Receiver<Result<RecordResult, String>>>,
    pub(super) error: Option<String>,
    /// Records opened to their details.
    open: std::collections::HashSet<i64>,
}

pub(super) enum RecordOperation {
    /// Connections (`before`: the last one shown, for the next page).
    Connections(Option<i64>),
    Events(Option<i64>),
}

pub(super) enum RecordResult {
    Connections(Option<i64>, Vec<ConnectionRecord>),
    Events(Option<i64>, Vec<AccountEvent>),
}

async fn execute(
    client: Arc<AuthenticatedClient>,
    operation: RecordOperation,
) -> Result<RecordResult> {
    Ok(match operation {
        RecordOperation::Connections(before) => {
            let list = client
                .request(|api| async move { api.records(None, before).await })
                .await?;
            RecordResult::Connections(before, list)
        }
        RecordOperation::Events(before) => {
            let list = client
                .request(|api| async move { api.account_events(before).await })
                .await?;
            RecordResult::Events(before, list)
        }
    })
}

fn small(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(theme::SMALL).color(MUTED)).wrap());
}

pub(super) fn duration(seconds: i64) -> String {
    let text = &t().records;
    let s = seconds.max(0) as u64;
    match (s / 3600, (s % 3600) / 60) {
        (0, 0) => (text.duration_seconds)(s),
        (0, m) => (text.duration_minutes)(m),
        (h, m) => (text.duration_hours)(h, m),
    }
}

pub(super) fn bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// `serde` name of a wire enum (`own`, `desktop`).
pub(super) fn wire_name<T: serde::Serialize>(value: T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

pub(super) fn party(p: &RecordParty) -> String {
    let account = if p.nickname.is_empty() {
        &p.username
    } else {
        &p.nickname
    };
    let account = if account.is_empty() {
        t().records.guest
    } else {
        account.as_str()
    };
    if p.name.is_empty() {
        account.to_owned()
    } else {
        format!("{account} · {}", p.name)
    }
}

pub(super) fn joined(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One label and its value.
fn row(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        ui.add_sized(
            [96.0, 18.0],
            egui::Label::new(RichText::new(label).size(theme::SMALL).color(MUTED)),
        );
        ui.vertical(value);
    });
}

fn record_details(ui: &mut egui::Ui, r: &ConnectionRecord) {
    let text = &t().records;
    let end = r.ended_at.unwrap_or_default();
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    row(ui, text.time, |ui| {
        let mut time = cards::when(r.started_at);
        if end > r.started_at {
            time.push_str(&format!(" – {}", cards::when(end)));
        }
        ui.label(time);
    });
    let reason = (text.end_reason)(&r.end_reason);
    if r.outcome == RecordOutcome::Ended && !reason.is_empty() {
        row(ui, text.ended, |ui| {
            ui.label(reason);
        });
    }
    if !r.ip.is_empty() || !r.direct {
        let client = if r.controller.platform == farwing_protocol::Platform::Web {
            text.web
        } else {
            text.app
        };
        row(ui, text.source, |ui| {
            ui.label(joined(&[&r.ip, client]));
        });
    }
    let route = r.viewer.as_ref().map_or("", |v| (text.route)(&v.route));
    if r.direct || !route.is_empty() {
        let relay = r
            .viewer
            .as_ref()
            .map(|v| v.relay.to_uppercase())
            .unwrap_or_default();
        row(ui, text.path, |ui| {
            ui.label(joined(&[
                if r.direct { text.direct } else { route },
                &relay,
            ]));
        });
    }
    if let Some(v) = r.viewer.as_ref().filter(|v| v.seconds > 0) {
        let size = if v.width > 0 {
            format!("{}×{}", v.width, v.height)
        } else {
            String::new()
        };
        let fps = (text.fps)(&format!("{:.1}", v.fps));
        let rtt = if v.rtt_ms > 0 {
            (text.rtt)(v.rtt_ms)
        } else {
            String::new()
        };
        let reconnects = v.reconnects.max(r.reconnects);
        let reconnects = if reconnects > 0 {
            (text.reconnects)(reconnects)
        } else {
            String::new()
        };
        row(ui, text.picture, |ui| {
            ui.label(joined(&[
                &size,
                &fps,
                &rtt,
                &(text.stalls)(v.stalls),
                &reconnects,
            ]));
        });
    }
    if let Some(h) = &r.host_report {
        if r.purpose == farwing_protocol::api::Purpose::Desktop {
            row(ui, text.control, |ui| {
                ui.label(if h.controlled {
                    text.controlled
                } else {
                    text.view_only
                });
            });
            if h.camera {
                row(ui, text.camera, |ui| {
                    ui.label(text.camera_viewed);
                });
            }
        }
        if !h.files.is_empty() {
            row(ui, text.files, |ui| {
                for f in &h.files {
                    let outcome = (text.file_outcome)(&wire_name(f.outcome));
                    let direction = if f.upload { text.upload } else { text.download };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{direction} · {} · {}", f.name, bytes(f.bytes)));
                        let done = f.outcome == farwing_protocol::api::FileOutcome::Done;
                        ui.label(RichText::new(outcome).color(if done { MUTED } else { AMBER }));
                    });
                }
                if h.more_files > 0 {
                    small(ui, &(text.more_files)(h.more_files));
                }
            });
        }
        if !h.ports.is_empty() {
            row(ui, text.ports, |ui| {
                ui.label(RichText::new(h.ports.join(", ")).monospace());
            });
        }
    }
}

fn record_card(ui: &mut egui::Ui, r: &ConnectionRecord, open: bool) -> bool {
    let text = &t().records;
    let mut toggled = false;
    ui.push_id(r.id, |ui| {
        cards::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let header = ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 120.0).max(200.0));
                    ui.label(format!(
                        "{}  →  {}",
                        party(&r.controller),
                        if r.host.name.is_empty() {
                            "—"
                        } else {
                            &r.host.name
                        }
                    ));
                    let route = r.viewer.as_ref().map_or("", |v| (text.route)(&v.route));
                    small(
                        ui,
                        &joined(&[
                            &cards::when(r.started_at),
                            (text.purpose)(&wire_name(r.purpose)),
                            (text.relation)(&wire_name(r.relation)),
                            (text.admission)(&r.admission),
                            if r.direct { text.direct } else { route },
                            if r.controller.platform == farwing_protocol::Platform::Web {
                                text.web
                            } else {
                                ""
                            },
                        ]),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let refused = (text.outcome)(&wire_name(r.outcome));
                    if r.outcome == RecordOutcome::Open {
                        cards::chip(ui, text.open, GREEN);
                    } else if !refused.is_empty() {
                        cards::chip(
                            ui,
                            refused,
                            if r.outcome == RecordOutcome::Busy {
                                AMBER
                            } else {
                                RED
                            },
                        );
                    } else {
                        small(
                            ui,
                            &duration(r.ended_at.unwrap_or(r.started_at) - r.started_at),
                        );
                    }
                });
            });
            let response = ui
                .interact(header.response.rect, ui.id().with("head"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            toggled = response.clicked();
            if open {
                record_details(ui, r);
            }
        });
    });
    toggled
}

pub(super) fn event_detail(e: &AccountEvent) -> String {
    let text = &t().records;
    let field = |key: &str| {
        e.detail
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
    };
    let mut parts: Vec<String> = Vec::new();
    if !field("device").is_empty() {
        parts.push(field("device").to_owned());
    }
    if !field("previous").is_empty() {
        parts.push((text.previous)(field("previous")));
    }
    if !field("friend").is_empty() {
        parts.push((text.friend)(field("friend")));
    }
    if !field("other").is_empty() {
        parts.push((text.other_device)(field("other")));
    }
    let action = (text.power_action)(field("action"));
    if !action.is_empty() {
        parts.push(action.to_owned());
    }
    parts.join(" · ")
}

fn event_card(ui: &mut egui::Ui, e: &AccountEvent) {
    let text = &t().records;
    ui.push_id(e.id, |ui| {
        cards::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let kind = (text.event)(&e.kind);
                    ui.label(if kind.is_empty() {
                        e.kind.as_str()
                    } else {
                        kind
                    });
                    let by = if e.actor.is_empty() {
                        String::new()
                    } else {
                        (text.by)(&e.actor)
                    };
                    small(
                        ui,
                        &joined(&[&cards::when(e.at), &event_detail(e), &by, &e.ip]),
                    );
                });
                if !e.ok {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        cards::chip(ui, text.failed, RED);
                    });
                }
            });
        });
    });
}

impl MacGuiApp {
    pub(super) fn request_records(&mut self, operation: RecordOperation) {
        let (sender, receiver) = mpsc::channel();
        self.history.pending = Some(receiver);
        self.history.error = None;
        let proxy = self.proxy.clone();
        self.rt.spawn(async move {
            let result = async {
                let client = Arc::new(AuthenticatedClient::from_saved_session()?);
                let result = execute(client.clone(), operation).await;
                client.close().await;
                result
            }
            .await;
            let _ = sender.send(result.map_err(|e| format!("{e:#}")));
            let _ = proxy.send_event(ViewerEvent::Wake);
        });
    }
    pub(super) fn finish_records(&mut self, result: std::result::Result<RecordResult, String>) {
        let page = crate::account::api::RECORD_PAGE;
        self.history.pending = None;
        match result {
            Ok(RecordResult::Connections(before, list)) => {
                self.history.more_connections = list.len() == page;
                match (&mut self.history.connections, before) {
                    (Some(shown), Some(_)) => shown.extend(list),
                    (shown, _) => *shown = Some(list),
                }
            }
            Ok(RecordResult::Events(before, list)) => {
                self.history.more_events = list.len() == page;
                match (&mut self.history.events, before) {
                    (Some(shown), Some(_)) => shown.extend(list),
                    (shown, _) => *shown = Some(list),
                }
            }
            Err(error) => self.history.error = Some(error),
        }
    }

    pub(super) fn draw_records(&mut self, ui: &mut egui::Ui) {
        if self.account.is_none() {
            cards::page_header(ui, t().records.page, "", |_| {});
            controls::page_scroll("guest-records").show(ui, |ui| {
                self.locked_card(ui);
                self.local_records(ui);
            });
            return;
        }
        if let Some(rx) = &self.history.pending {
            match rx.try_recv() {
                Ok(result) => self.finish_records(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.finish_records(Err(t().app.request_send_failed.into()))
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let text = &t().records;
        let tab = self.history.tab;
        let shown = match tab {
            RecordsTab::Connections => self.history.connections.is_some(),
            RecordsTab::Events => self.history.events.is_some(),
        };
        if !shown && self.history.pending.is_none() && self.history.error.is_none() {
            self.request_records(match tab {
                RecordsTab::Connections => RecordOperation::Connections(None),
                RecordsTab::Events => RecordOperation::Events(None),
            });
        }
        if self.history.pending.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        let loading = self.history.pending.is_some();
        let mut refresh = false;
        let mut more = false;
        crate::ui::controls::page_scroll("records-page").show(ui, |ui| {
            cards::page_header(ui, text.page, "", |ui| {
                if loading {
                    ui.add_sized(
                        [theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT],
                        egui::Spinner::new().size(18.0),
                    );
                } else {
                    refresh = super::assist_components::glyph(
                        ui,
                        Icon::Refresh,
                        t().common.refresh,
                        MUTED,
                    )
                    .clicked();
                }
            });
            if tabs(
                ui,
                &mut self.history.tab,
                &[
                    (RecordsTab::Connections, text.tab_connections),
                    (RecordsTab::Events, text.tab_events),
                ],
            ) {
                self.history.error = None;
            }
            ui.add_space(12.0);
            if let Some(error) = &self.history.error {
                cards::banner(ui, error, Tone::Warning);
            }
            self.local_records(ui);
            match self.history.tab {
                RecordsTab::Connections => {
                    let Some(list) = &self.history.connections else {
                        if loading {
                            small(ui, text.loading);
                        }
                        return;
                    };
                    if list.is_empty() {
                        empty(ui, text.empty);
                        return;
                    }
                    let mut toggled = None;
                    for r in list {
                        if record_card(ui, r, self.history.open.contains(&r.id)) {
                            toggled = Some(r.id);
                        }
                    }
                    if let Some(id) = toggled
                        && !self.history.open.remove(&id)
                    {
                        self.history.open.insert(id);
                    }
                    if self.history.more_connections {
                        ui.add_space(8.0);
                        ui.vertical_centered(|ui| {
                            more = ui
                                .add_enabled(
                                    !loading,
                                    crate::ui::controls::secondary(text.load_more),
                                )
                                .clicked();
                        });
                    }
                }
                RecordsTab::Events => {
                    let Some(list) = &self.history.events else {
                        if loading {
                            small(ui, text.loading);
                        }
                        return;
                    };
                    if list.is_empty() {
                        empty(ui, text.empty);
                        return;
                    }
                    for e in list {
                        event_card(ui, e);
                    }
                    if self.history.more_events {
                        ui.add_space(8.0);
                        ui.vertical_centered(|ui| {
                            more = ui
                                .add_enabled(
                                    !loading,
                                    crate::ui::controls::secondary(text.load_more),
                                )
                                .clicked();
                        });
                    }
                }
            }
            ui.add_space(16.0);
        });
        if refresh {
            match self.history.tab {
                RecordsTab::Connections => self.history.connections = None,
                RecordsTab::Events => self.history.events = None,
            }
            self.history.error = None;
        }
        if more {
            let operation = match self.history.tab {
                RecordsTab::Connections => RecordOperation::Connections(
                    self.history
                        .connections
                        .as_ref()
                        .and_then(|l| l.last())
                        .map(|r| r.id),
                ),
                RecordsTab::Events => RecordOperation::Events(
                    self.history
                        .events
                        .as_ref()
                        .and_then(|l| l.last())
                        .map(|e| e.id),
                ),
            };
            self.request_records(operation);
        }
    }

    fn local_records(&mut self, ui: &mut egui::Ui) {
        if self.records.0.is_empty() {
            return;
        }
        ui.collapsing(tr("本地连接记录", "Local connection records"), |ui| {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [ui.available_width() - 136.0, theme::CONTROL_HEIGHT],
                    singleline_input(&mut self.record_search)
                        .hint_text(tr("搜索记录", "Search records")),
                );
                if ui.button(tr("清空记录", "Clear records")).clicked() {
                    let empty = ConnectionRecordStore::default();
                    match empty.save() {
                        Ok(()) => self.records = empty,
                        Err(e) => self.report_save(Err(e)),
                    }
                }
            });
            let query = self.record_search.trim().to_lowercase();
            for row in &self.records.0 {
                let title = joined(&[&row.host_name, &row.target_label]);
                let detail = joined(&[
                    &cards::when(row.timestamp),
                    record_label(&row.mode),
                    record_label(&row.auth_mode),
                ]);
                let outcome = record_label(&row.outcome);
                if !matches(&query, &[&title, &detail, outcome]) {
                    continue;
                }
                cards::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_max_width(ui.available_width() - 120.0);
                            ui.label(title);
                            small(ui, &detail);
                        });
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            cards::chip(
                                ui,
                                outcome,
                                match row.outcome.as_str() {
                                    "connected" => GREEN,
                                    "failed" => RED,
                                    _ => MUTED,
                                },
                            );
                        });
                    });
                });
            }
        });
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
