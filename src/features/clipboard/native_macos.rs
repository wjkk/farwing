//! macOS NSPasteboard backend for CLIPBOARD v2 (`CF_UNICODETEXT` / UTF-16LE wire format
//! for seamless interoperability with Windows and Web Farwing clients).
use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    OnceLock,
    mpsc::{Receiver, SyncSender, sync_channel},
};

/// Windows `CF_UNICODETEXT` standard clipboard format ID.
const CF_UNICODETEXT: u32 = 13;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileSummary {
    pub count: u32,
    pub bytes: u64,
    pub first_name: String,
}

#[derive(Clone)]
pub(crate) struct FileOffer;

pub(super) struct PreparedFiles {
    summary: FileSummary,
}

impl PreparedFiles {
    pub fn summary(&self) -> FileSummary {
        self.summary.clone()
    }
}

pub(super) enum Command {
    Activate(Weak<Inner>),
    Remove(u64),
    Offer(Weak<Inner>, u64, u32, Vec<wire::Format>, bool),
    Request(Weak<Inner>, u64, u32, Body),
    Release(u64, u32),
    PublishFiles(
        Weak<Inner>,
        u64,
        PreparedFiles,
        tokio::sync::oneshot::Sender<Result<(), String>>,
    ),
    Shutdown,
}

struct Worker {
    sender: SyncSender<Command>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

static WORKER: OnceLock<std::result::Result<Worker, String>> = OnceLock::new();

pub(super) fn start() -> Result<()> {
    WORKER
        .get_or_init(|| {
            let (sender, receiver) = sync_channel(128);
            let thread = std::thread::Builder::new()
                .name("macos-clipboard".into())
                .spawn(move || run_worker(receiver))
                .map_err(|e| format!("failed to start macOS clipboard thread: {e}"))?;
            Ok(Worker {
                sender,
                thread: Mutex::new(Some(thread)),
            })
        })
        .as_ref()
        .map(|_| ())
        .map_err(|e| anyhow!("{e}"))
}

pub(super) fn post(command: Command) -> Result<()> {
    let Some(Ok(worker)) = WORKER.get() else {
        bail!("macOS clipboard worker not started");
    };
    worker
        .sender
        .try_send(command)
        .map_err(|_| anyhow!("macOS clipboard command queue full"))
}

pub(super) fn pump() {}

pub(super) fn shutdown() {
    if let Some(Ok(worker)) = WORKER.get() {
        let _ = worker.sender.try_send(Command::Shutdown);
        if let Some(handle) = lock(&worker.thread).take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn prepare_files(
    _paths: Vec<PathBuf>,
    _allowed: impl Fn() -> bool,
) -> Result<PreparedFiles> {
    bail!("clipboard file drag publishing is not supported on macOS yet")
}

pub(super) fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.encode_utf16().count() < 260
        && !s.contains(['\0', ':'])
        && !s.starts_with(['\\', '/'])
        && s.split(['\\', '/']).all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && !p.ends_with(['.', ' '])
                && !p.chars().any(|c| c < ' ' || "<>\"|?*".contains(c))
        })
}

fn utf8_to_utf16le_nul(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0u16)) {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn utf16le_to_utf8(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 {
        return Some(String::new());
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16(&units).ok()
}

fn unicode_text_format() -> Format {
    Format {
        id: CF_UNICODETEXT,
        name: String::new(),
    }
}

fn run_worker(receiver: Receiver<Command>) {
    let mut sessions: HashMap<u64, Weak<Inner>> = HashMap::new();
    // Remember last published text per (session_id, offer_number).
    let mut published: HashMap<(u64, u32), String> = HashMap::new();
    let mut last_change_count = crate::platform::macos::clipboard::change_count();

    loop {
        match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(Command::Shutdown) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Command::Activate(weak)) => {
                if let Some(inner) = weak.upgrade() {
                    sessions.insert(inner.id, weak);
                }
            }
            Ok(Command::Remove(id)) => {
                sessions.remove(&id);
                published.retain(|&(sid, _), _| sid != id);
            }
            Ok(Command::Release(id, offer)) => {
                published.remove(&(id, offer));
            }
            Ok(Command::PublishFiles(_, _, _, reply)) => {
                let _ = reply.send(Err("file clipboard publish unsupported on macOS".into()));
            }
            Ok(Command::Offer(weak, epoch, offer, formats, _pulled)) => {
                let Some(inner) = weak.upgrade() else {
                    continue;
                };
                if !inner.valid(epoch) {
                    continue;
                }
                let Some(text_fmt) = formats.iter().find(|f| f.id == CF_UNICODETEXT) else {
                    continue;
                };
                let fmt = text_fmt.clone();
                if let Ok(raw) = inner.data(epoch, offer, &fmt)
                    && let Some(text) = utf16le_to_utf8(&raw)
                {
                    if crate::platform::macos::clipboard::write_text(&text) {
                        // Record the new change count immediately so we never echo remote text back.
                        last_change_count = crate::platform::macos::clipboard::change_count();
                    }
                }
            }
            Ok(Command::Request(weak, epoch, req_id, body)) => {
                let Some(inner) = weak.upgrade() else {
                    continue;
                };
                if !inner.valid(epoch) {
                    inner.refuse(
                        req_id,
                        farwing_protocol::peer::error_code::UNAVAILABLE,
                        wire::reason::PAUSED,
                    );
                    continue;
                }
                match body {
                    Body::Pull(_) => {
                        let text = crate::platform::macos::clipboard::read_text();
                        let offer = inner.next_offer();
                        let formats = if let Some(text) = text {
                            published.insert((inner.id, offer), text);
                            vec![unicode_text_format()]
                        } else {
                            Vec::new()
                        };
                        let _ = inner.respond(
                            epoch,
                            req_id,
                            Body::Offer(wire::Offer { offer, formats }),
                        );
                    }
                    Body::Fetch(fetch) => {
                        let want_unicode = fetch
                            .format
                            .as_ref()
                            .is_some_and(|f| f.id == CF_UNICODETEXT);
                        if !want_unicode {
                            inner.refuse(
                                req_id,
                                farwing_protocol::peer::error_code::NOT_FOUND,
                                wire::reason::FORMAT_UNAVAILABLE,
                            );
                            continue;
                        }
                        let text = published
                            .get(&(inner.id, fetch.offer))
                            .cloned()
                            .or_else(crate::platform::macos::clipboard::read_text);
                        if let Some(text) = text {
                            let bytes = utf8_to_utf16le_nul(&text);
                            let _ = inner.respond_data(epoch, req_id, fetch.stream, bytes);
                        } else {
                            inner.refuse(
                                req_id,
                                farwing_protocol::peer::error_code::NOT_FOUND,
                                wire::reason::FORMAT_UNAVAILABLE,
                            );
                        }
                    }
                    _ => {
                        inner.refuse(
                            req_id,
                            farwing_protocol::peer::error_code::FORBIDDEN,
                            wire::reason::FILES_OFF,
                        );
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }

        // Poll NSPasteboard changeCount for local copies and broadcast to active auto-sync sessions.
        sessions.retain(|_, w| w.strong_count() > 0);
        if sessions.is_empty() {
            last_change_count = crate::platform::macos::clipboard::change_count();
            continue;
        }
        let now_count = crate::platform::macos::clipboard::change_count();
        if now_count != last_change_count {
            last_change_count = now_count;
            let text = crate::platform::macos::clipboard::read_text();
            for weak in sessions.values() {
                let Some(inner) = weak.upgrade() else {
                    continue;
                };
                if !inner.auto.load(Ordering::Acquire) {
                    continue;
                }
                let epoch = inner.epoch.load(Ordering::Acquire);
                if !inner.valid(epoch) {
                    continue;
                }
                if let Some(ref text) = text {
                    if let Ok(offer) = inner.offer(epoch, vec![unicode_text_format()]) {
                        published.retain(|&(sid, _), _| sid != inner.id);
                        published.insert((inner.id, offer), text.clone());
                    }
                }
            }
        }
    }
}
