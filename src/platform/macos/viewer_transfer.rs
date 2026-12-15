//! Session file manager and Finder drop target.
use super::*;
use file_transfer::{
    model::{FileEntry, entry},
    service::{Command, Direction, Handle, Listing, Record, Snapshot, TaskState},
    wire::conflict,
};
use std::path::PathBuf;

const ROOTS: &str = ":/";
const DEFAULT: &str = ":/Default";

pub(super) struct TransferDrawer {
    local: Pane,
    remote: Pane,
    policy: i32,
    mutation: u64,
    generation: u64,
}

impl Default for TransferDrawer {
    fn default() -> Self {
        Self {
            local: Pane::default(),
            remote: Pane::default(),
            policy: conflict::RENAME,
            mutation: 0,
            generation: 0,
        }
    }
}

#[derive(Default)]
struct Pane {
    selected: Option<String>,
    edit: Option<Edit>,
}

enum Edit {
    Create(String),
    Rename(String),
    Delete,
}

fn parent(path: &str) -> String {
    let path = path.trim_end_matches(['/', '\\']);
    match path.rfind(['/', '\\']) {
        Some(0) => "/".into(),
        Some(2) if path.as_bytes()[1] == b':' => path[..3].into(),
        Some(i) if i > 1 => path[..i].into(),
        _ => ROOTS.into(),
    }
}

pub(super) fn bytes(n: u64) -> String {
    for (unit, label) in [(1 << 30, "GiB"), (1 << 20, "MiB"), (1024, "KiB")] {
        if n >= unit {
            return format!("{:.1} {label}", n as f64 / unit as f64);
        }
    }
    format!("{n} B")
}

impl Pane {
    fn selection<'a>(&self, list: &'a Listing) -> Option<&'a FileEntry> {
        let path = self.selected.as_ref()?;
        list.entries.iter().find(|entry| entry.full_path == *path)
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        remote: bool,
        list: &Listing,
        busy: bool,
    ) -> Option<Command> {
        let mut visit = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(if remote { "远端" } else { "本机" });
            if ui.button("快速访问 :/").clicked() {
                visit = Some(ROOTS.into());
            }
            if ui
                .add_enabled(list.path != ROOTS, egui::Button::new("上一级"))
                .clicked()
            {
                visit = Some(parent(&list.path));
            }
            if ui.button("刷新").clicked() {
                visit = Some(list.path.clone());
            }
            if list.busy {
                ui.spinner();
            }
        });
        ui.add(egui::Label::new(&list.path).truncate())
            .on_hover_text(&list.path);
        if let Some(error) = &list.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt((remote, &list.path))
            .max_height(145.0)
            .auto_shrink([false, false])
            .show_rows(ui, height, list.entries.len(), |ui, rows| {
                for row in rows {
                    let item = &list.entries[row];
                    let folder = matches!(item.entry_type, entry::DIRECTORY | entry::DRIVE);
                    let label = if folder {
                        format!("▸  {}", item.name)
                    } else if item.entry_type == entry::FILE {
                        format!("{}    {}", item.name, bytes(item.size))
                    } else {
                        format!("{}  ·  链接", item.name)
                    };
                    let selected = self.selected.as_ref() == Some(&item.full_path);
                    let response = ui
                        .add_sized(
                            [ui.available_width(), height],
                            egui::Button::selectable(selected, label).truncate(),
                        )
                        .on_hover_text(&item.full_path);
                    if response.clicked() {
                        self.selected = Some(item.full_path.clone());
                        self.edit = None;
                    }
                    if folder
                        && (response.double_clicked() || (list.path == ROOTS && response.clicked()))
                    {
                        visit = Some(item.full_path.clone());
                    }
                }
            });
        let item = self.selection(list);
        let editable = list.path != ROOTS && !list.busy && list.error.is_none() && !busy;
        let selected =
            item.filter(|f| editable && matches!(f.entry_type, entry::DIRECTORY | entry::FILE));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    item.is_some_and(|e| e.entry_type == entry::DIRECTORY),
                    egui::Button::new("打开"),
                )
                .clicked()
            {
                visit = self.selected.clone();
            }
            if ui
                .add_enabled(editable, egui::Button::new("新建文件夹"))
                .clicked()
            {
                self.edit = Some(Edit::Create(String::new()));
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("重命名"))
                .clicked()
                && let Some(item) = selected
            {
                self.edit = Some(Edit::Rename(item.name.clone()));
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("删除"))
                .clicked()
            {
                self.edit = Some(Edit::Delete);
            }
        });
        if let Some(path) = visit {
            *self = Self::default();
            return Some(Command::Browse(remote, path));
        }
        let edit = self.edit.as_mut()?;
        let mut command = None;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let ready = match edit {
                Edit::Create(name) | Edit::Rename(name) => {
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .desired_width(150.0)
                            .hint_text("名称"),
                    );
                    !name.trim().is_empty()
                }
                Edit::Delete => {
                    if let Some(file) = selected {
                        ui.label(format!("确认永久删除「{}」？", file.name));
                    }
                    selected.is_some()
                }
            };
            if ui
                .add_enabled(ready && editable, egui::Button::new("确认"))
                .clicked()
            {
                command = match edit {
                    Edit::Create(name) => {
                        Some(Command::Create(remote, list.path.clone(), name.clone()))
                    }
                    Edit::Rename(name) => {
                        selected.map(|f| Command::Rename(remote, f.full_path.clone(), name.clone()))
                    }
                    Edit::Delete => selected.map(|f| {
                        Command::Delete(
                            remote,
                            f.full_path.clone(),
                            f.entry_type == entry::DIRECTORY,
                        )
                    }),
                };
            }
            close = ui.button("取消").clicked();
        });
        if close || command.is_some() {
            self.edit = None;
        }
        command
    }
}

impl TransferDrawer {
    fn show(&mut self, ui: &mut egui::Ui, handle: &Handle, snapshot: &Snapshot) -> Result<()> {
        let refresh = snapshot.mutation != self.mutation;
        self.mutation = snapshot.mutation;
        for (remote, list) in [(false, &snapshot.local), (true, &snapshot.remote)] {
            if list.path.is_empty()
                || refresh
                || (remote && self.generation != snapshot.connection_generation)
            {
                let path = if list.path.is_empty() {
                    ROOTS.into()
                } else {
                    list.path.clone()
                };
                handle.send(Command::Browse(remote, path))?;
            }
        }
        self.generation = snapshot.connection_generation;
        let command = ui.columns(2, |cols| {
            let local = self.local.show(
                &mut cols[0],
                false,
                &snapshot.local,
                snapshot.operation_busy,
            );
            let remote = self.remote.show(
                &mut cols[1],
                true,
                &snapshot.remote,
                snapshot.operation_busy,
            );
            local.or(remote)
        });
        if let Some(command) = command {
            handle.send(command)?;
        }
        ui.separator();
        let policy = &mut self.policy;
        ui.horizontal_wrapped(|ui| -> Result<()> {
            ui.label("同名文件");
            ui.selectable_value(policy, conflict::RENAME, "重命名");
            ui.selectable_value(policy, conflict::OVERWRITE, "覆盖");
            ui.selectable_value(policy, conflict::SKIP, "跳过");
            for (direction, label, pane, from, to) in [
                (
                    Direction::Upload,
                    "上传 →",
                    &self.local,
                    &snapshot.local,
                    &snapshot.remote,
                ),
                (
                    Direction::Download,
                    "← 下载",
                    &self.remote,
                    &snapshot.remote,
                    &snapshot.local,
                ),
            ] {
                let source = pane.selection(from).filter(|f| {
                    matches!(f.entry_type, entry::FILE | entry::DIRECTORY)
                        && from.path != ROOTS
                        && !to.busy
                        && to.error.is_none()
                        && !to.path.is_empty()
                        && to.path != ROOTS
                });
                if ui
                    .add_enabled(source.is_some(), egui::Button::new(label))
                    .clicked()
                    && let Some(file) = source
                {
                    handle.send(Command::Add(vec![Record::new(
                        direction,
                        file.full_path.clone(),
                        to.path.clone(),
                        *policy,
                    )]))?;
                }
            }
            if ui.button("清除已完成").clicked() {
                handle.send(Command::ClearCompleted)?;
            }
            Ok(())
        })
        .inner?;
        for record in snapshot.records.iter().rev() {
            let progress = snapshot.progress.get(&record.key);
            let done = progress
                .map_or(record.confirmed, |p| p.bytes)
                .max(record.confirmed);
            let speed = progress.map_or(0, |p| p.speed as u64);
            let fraction = if record.state == TaskState::Done {
                1.0
            } else {
                done as f32 / record.total.max(1) as f32
            };
            ui.horizontal_wrapped(|ui| -> Result<()> {
                let direction = if record.direction == Direction::Upload {
                    "上传"
                } else {
                    "下载"
                };
                let name = record.source.rsplit(['/', '\\']).next().unwrap_or_default();
                ui.label(format!("{direction} · {name} · {}", record.state.label()))
                    .on_hover_text(&record.source);
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(110.0)
                        .show_percentage(),
                );
                ui.label(format!(
                    "{} / {} · {}/s",
                    bytes(done),
                    bytes(record.total),
                    bytes(speed)
                ));
                if matches!(record.state, TaskState::Paused | TaskState::Failed)
                    && ui.button("继续").clicked()
                {
                    handle.send(Command::Resume(record.key.clone()))?;
                }
                if !matches!(
                    record.state,
                    TaskState::Done | TaskState::Cancelled | TaskState::Skipped
                ) && ui.button("取消").clicked()
                {
                    handle.send(Command::Cancel(record.key.clone()))?;
                }
                Ok(())
            })
            .inner?;
            if let Some(error) = &record.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        }
        Ok(())
    }
}

impl ActiveViewer {
    pub(super) fn files_drawer(&mut self, ui: &mut egui::Ui, sc: &StreamControlHandle) {
        let Some(handle) = lock_state(&self.state).files.clone() else {
            return;
        };
        let snapshot = handle.snapshot();
        if let Some(error) = &snapshot.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if !snapshot.connected {
            ui.label(if !sc.file_transfer().allowed() {
                "远端未授权文件传输"
            } else {
                "远端文件传输未就绪"
            });
            return;
        }
        if let Err(error) = self.transfer.show(ui, &handle, &snapshot) {
            self.set_hud_notice(error.to_string());
        }
    }

    fn drop_target(snapshot: &Snapshot) -> &str {
        match snapshot.remote.path.as_str() {
            "" | ROOTS => DEFAULT,
            path => path,
        }
    }

    pub(crate) fn enqueue_drop_upload(&mut self, paths: Vec<PathBuf>) {
        let handle = lock_state(&self.state).files.clone();
        let Some(handle) = handle else {
            self.set_hud_notice("文件传输尚未连接");
            return;
        };
        let snapshot = handle.snapshot();
        if !snapshot.connected || snapshot.remote.error.is_some() {
            self.set_hud_notice("远端目录不可用，请在文件面板中检查连接和路径");
            return;
        }
        let Some(first) = paths.first() else { return };
        let name = first
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut records = Vec::new();
        for path in paths {
            let Some(source) = path.to_str() else {
                self.set_hud_notice("文件路径编码无效");
                return;
            };
            records.push(Record::new(
                Direction::Upload,
                source.into(),
                Self::drop_target(&snapshot).into(),
                self.transfer.policy,
            ));
        }
        match handle.send(Command::Add(records)) {
            Ok(()) => self.set_hud_notice(format!("已加入上传队列：{name}")),
            Err(error) => self.set_hud_notice(error.to_string()),
        }
    }

    pub(super) fn drop_banner(&self, ui: &egui::Ui, canvas: egui::Rect) {
        let handle = lock_state(&self.state).files.clone();
        let snapshot = handle.map(|h| h.snapshot()).unwrap_or_default();
        let label = match Self::drop_target(&snapshot) {
            _ if !snapshot.connected || snapshot.remote.error.is_some() => {
                "远端文件传输不可用".into()
            }
            DEFAULT => "松开以上传到远端下载目录".into(),
            path => format!("松开以上传到远端 {path}"),
        };
        let rect =
            egui::Rect::from_center_size(canvas.center(), egui::vec2(canvas.width() * 0.85, 64.0));
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(
            rect,
            12.0,
            egui::Color32::from_rgba_unmultiplied(21, 88, 155, 215),
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(18.0),
            egui::Color32::WHITE,
        );
    }
}
