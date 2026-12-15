//! macOS NSPasteboard adapter for CLIPBOARD v2.
use super::*;
use crate::features::file_transfer::storage;
use crate::platform::macos::clipboard as pasteboard;
use anyhow::Context;
use image::{DynamicImage, ImageFormat, ImageReader};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    OnceLock,
    mpsc::{Receiver, SyncSender, sync_channel},
};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    time::UNIX_EPOCH,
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
    items: Vec<LocalFile>,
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
    Received(Weak<Inner>, u64, u64, i64, Result<Incoming>),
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
        let _ = worker.sender.send(Command::Shutdown);
        if let Some(handle) = lock(&worker.thread).take() {
            let _ = handle.join();
        }
    }
}

const FILETIME_EPOCH: u64 = 116_444_736_000_000_000;
const DIRECTORY: u32 = 0x10;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

struct LocalFile {
    path: PathBuf,
    device: u64,
    inode: u64,
    item: FileItem,
}

impl LocalFile {
    fn read(&self, request: &wire::ReadFile) -> Result<Vec<u8>> {
        ensure!(
            request.length as usize <= FILE_BLOCK,
            "clipboard block too large"
        );
        ensure!(
            self.item.attributes & DIRECTORY == 0,
            "cannot read a directory"
        );
        let path = storage::local_path(self.path.to_str().context("invalid path")?)?;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        storage::check_handle(&file, path.parent().context("missing parent")?)?;
        let m = file.metadata()?;
        ensure!(
            m.is_file()
                && m.dev() == self.device
                && m.ino() == self.inode
                && m.len() == self.item.size,
            "clipboard file changed"
        );
        let size = self
            .item
            .size
            .saturating_sub(request.offset)
            .min(u64::from(request.length));
        let mut data = vec![0; size as usize];
        file.seek(SeekFrom::Start(request.offset))?;
        file.read_exact(&mut data)?;
        Ok(data)
    }
}

pub(super) fn prepare_files(
    paths: Vec<PathBuf>,
    allowed: impl Fn() -> bool,
) -> Result<PreparedFiles> {
    ensure!(
        !paths.is_empty() && paths.len() <= MAX_FILES,
        "invalid clipboard file count"
    );
    let mut items = Vec::new();
    let mut names = HashSet::new();
    let mut bytes = 0u64;
    let mut pending: Vec<_> = paths
        .into_iter()
        .rev()
        .map(|p| (p, String::new()))
        .collect();
    while let Some((path, prefix)) = pending.pop() {
        ensure!(allowed(), "clipboard cancelled");
        let path = storage::local_path(path.to_str().context("invalid clipboard path")?)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid clipboard filename")?;
        ensure!(!name.contains('\\'), "invalid clipboard filename");
        let relative = format!("{prefix}{name}");
        ensure!(
            safe_name(&relative) && names.insert(relative.to_lowercase()),
            "unsafe or duplicate clipboard path"
        );
        let m = path.symlink_metadata()?;
        ensure!(m.is_dir() || m.is_file(), "unsupported clipboard item");
        if m.is_dir() {
            for entry in fs::read_dir(&path)? {
                ensure!(
                    pending.len() + items.len() + 1 < MAX_FILES,
                    "too many clipboard files"
                );
                pending.push((entry?.path(), format!("{relative}\\")));
            }
        }
        let size = if m.is_dir() { 0 } else { m.len() };
        bytes = bytes.checked_add(size).context("clipboard size overflow")?;
        let mtime = m
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| FILETIME_EPOCH + (time.as_nanos() / 100) as u64);
        items.push(LocalFile {
            path,
            device: m.dev(),
            inode: m.ino(),
            item: FileItem {
                path: relative,
                attributes: if m.is_dir() { DIRECTORY } else { 0x80 },
                mtime,
                size,
            },
        });
    }
    let summary = FileSummary {
        count: items.len() as u32,
        bytes,
        first_name: items[0].item.path.clone(),
    };
    Ok(PreparedFiles { summary, items })
}

pub(super) fn safe_name(s: &str) -> bool {
    s.encode_utf16().count() < 260 && storage::safe_relative(s).is_ok()
}

fn decode_image(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DATA as u64);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn png_to_cf_dib(png: &[u8]) -> Result<Vec<u8>> {
    let image = decode_image(png, ImageFormat::Png)?;
    ensure!(
        u64::from(image.width()) * u64::from(image.height()) <= (MAX_DATA / 4) as u64,
        "DIB too large"
    );
    let image = image.into_rgba8();
    let mut bmp = Cursor::new(Vec::new());
    image.write_to(&mut bmp, ImageFormat::Bmp)?;
    let mut bytes = bmp.into_inner();
    bytes.drain(..14);
    ensure!(bytes.len() <= MAX_DATA, "DIB too large");
    Ok(bytes)
}

fn cf_dib_to_png(dib: &[u8]) -> Result<Vec<u8>> {
    ensure!((40..=MAX_DATA).contains(&dib.len()), "invalid DIB size");
    let field = |i| u32::from_le_bytes(dib[i..i + 4].try_into().unwrap());
    let header = field(0);
    ensure!(
        matches!(header, 40 | 52 | 56 | 108 | 124),
        "unsupported DIB header"
    );
    let bits = u16::from_le_bytes([dib[14], dib[15]]);
    let mut colors = field(32);
    if colors == 0 && bits <= 8 {
        colors = 1 << bits;
    }
    // BI_BITFIELDS masks follow BITMAPINFOHEADER and are embedded in V4/V5.
    let masks = match (header, field(16)) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let offset = u64::from(header) + masks + u64::from(colors) * 4;
    ensure!(offset < dib.len() as u64, "invalid DIB pixel offset");
    let mut bmp = Vec::with_capacity(dib.len() + 14);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(dib.len() as u32 + 14).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&(offset as u32 + 14).to_le_bytes());
    bmp.extend_from_slice(dib);
    let image = decode_image(&bmp, ImageFormat::Bmp)?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png)?;
    ensure!(png.get_ref().len() <= MAX_DATA, "PNG too large");
    Ok(png.into_inner())
}

fn utf8_to_utf16le_nul(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0u16)) {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn utf16le_to_utf8(bytes: &[u8]) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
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

enum Published {
    Files(PreparedFiles),
    Data {
        png: Option<Vec<u8>>,
        text: Option<String>,
    },
}

impl Published {
    fn current(inner: &Inner, epoch: u64) -> Result<Self> {
        if inner.file_allowed()
            && let Some(list) = pasteboard::read_file_urls()
        {
            let paths = list.lines().map(PathBuf::from).collect();
            return prepare_files(paths, || inner.valid(epoch) && inner.file_allowed())
                .map(Self::Files);
        }
        Ok(Self::Data {
            png: pasteboard::read_image_png(),
            text: pasteboard::read_text(),
        })
    }

    fn formats(&self) -> Vec<Format> {
        let format = |id, name: &str| Format {
            id,
            name: name.into(),
        };
        match self {
            Self::Files(_) => vec![
                format(0xc002, "FileGroupDescriptorW"),
                format(0xc003, "FileContents"),
            ],
            Self::Data { png, text } => {
                let mut formats = Vec::new();
                if png.is_some() {
                    formats.push(format(0xc001, "PNG"));
                    formats.push(format(CF_DIB, ""));
                }
                if text.is_some() {
                    formats.push(format(CF_UNICODETEXT, ""));
                }
                formats
            }
        }
    }

    fn fetch(&self, format: &Format) -> Result<Vec<u8>> {
        let Self::Data { png, text } = self else {
            bail!("not a data offer")
        };
        match format.id {
            CF_UNICODETEXT => {
                let text = text.as_ref().context("no text")?;
                ensure!(text.encode_utf16().count() < MAX_DATA / 2, "text too large");
                Ok(utf8_to_utf16le_nul(text))
            }
            CF_DIB => png_to_cf_dib(png.as_deref().context("no image")?),
            _ if format.name.eq_ignore_ascii_case("PNG") => {
                Ok(png.as_ref().context("no PNG")?.clone())
            }
            _ => bail!("unsupported clipboard format"),
        }
    }
}

#[derive(Default)]
struct Offers {
    current: HashMap<u64, (u32, Published)>,
    // A peer may still be pasting a previously requested list after another copy.
    reading: HashMap<(u64, u32), PreparedFiles>,
}

impl Offers {
    fn publish(
        &mut self,
        inner: &Inner,
        epoch: u64,
        source: Published,
        pull: Option<u32>,
    ) -> Result<()> {
        let formats = source.formats();
        let offer = if let Some(id) = pull {
            let offer = inner.next_offer();
            inner.respond(epoch, id, Body::Offer(wire::Offer { offer, formats }))?;
            offer
        } else {
            inner.offer(epoch, formats)?
        };
        self.current.insert(inner.id, (offer, source));
        Ok(())
    }

    fn serve(&mut self, inner: &Inner, epoch: u64, id: u32, body: Body) -> Result<()> {
        ensure!(inner.valid(epoch), "expired clipboard session");
        let sid = inner.id;
        match body {
            Body::Pull(_) => {
                self.publish(inner, epoch, Published::current(inner, epoch)?, Some(id))
            }
            Body::Fetch(fetch) => {
                let (_, source) = self
                    .current
                    .get(&sid)
                    .filter(|(n, _)| *n == fetch.offer)
                    .context("expired offer")?;
                let data = source.fetch(fetch.format.as_ref().context("missing format")?)?;
                inner.respond_data(epoch, id, fetch.stream, data)
            }
            Body::ListFiles(list) if inner.file_allowed() => {
                let key = (sid, list.offer);
                if !self.reading.contains_key(&key) {
                    ensure!(self.reading.len() < 32, "too many clipboard reads");
                    ensure!(
                        matches!(self.current.get(&sid), Some((n, Published::Files(_))) if *n == list.offer),
                        "expired file offer"
                    );
                    let Some((_, Published::Files(files))) = self.current.remove(&sid) else {
                        unreachable!()
                    };
                    self.reading.insert(key, files);
                }
                let items = self.reading[&key]
                    .items
                    .iter()
                    .map(|f| f.item.clone())
                    .collect();
                let files = wire::Files { items };
                ensure!(
                    files.encoded_len() + 16 <= wire::MAX_MESSAGE,
                    "clipboard file list too large"
                );
                inner.respond(epoch, id, Body::Files(files))
            }
            Body::ReadFile(read) if inner.file_allowed() => {
                let file = self
                    .reading
                    .get(&(sid, read.offer))
                    .and_then(|f| f.items.get(read.index as usize))
                    .context("expired file or invalid index")?;
                inner.respond_data(epoch, id, read.stream, file.read(&read)?)
            }
            _ => bail!("unsupported clipboard request"),
        }
    }
}

pub(super) struct Download {
    root: PathBuf,
    urls: Vec<String>,
}

impl Drop for Download {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn download(inner: &Inner, epoch: u64, offer: u32, current: impl Fn() -> bool) -> Result<Download> {
    let items = inner.descriptors(epoch, offer)?;
    ensure!(
        !items.is_empty() && items.len() <= MAX_FILES,
        "invalid clipboard list"
    );
    let mut remaining = MAX_DATA as u64;
    let mut names = HashSet::new();
    for item in &items {
        ensure!(
            safe_name(&item.path) && names.insert(item.path.replace('\\', "/").to_lowercase()),
            "unsafe clipboard path"
        );
        ensure!(
            item.attributes & DIRECTORY == 0 || item.size == 0,
            "invalid directory size"
        );
        remaining = remaining
            .checked_sub(item.size)
            .context("clipboard files exceed 128 MiB")?;
    }
    let base = std::env::temp_dir().join("farwing-clipboard");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&base)?;
    ensure!(
        base.symlink_metadata()?.is_dir(),
        "invalid clipboard directory"
    );
    let root = base.join(uuid::Uuid::new_v4().to_string());
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let mut result = Download {
        root,
        urls: Vec::new(),
    };
    let mut roots = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        ensure!(current() && inner.file_allowed(), "clipboard cancelled");
        let relative = storage::safe_relative(&item.path)?;
        let top = relative
            .components()
            .next()
            .context("empty name")?
            .as_os_str();
        if roots.insert(top.to_os_string()) {
            result.urls.push(
                result
                    .root
                    .join(top)
                    .to_str()
                    .context("invalid clipboard path")?
                    .into(),
            );
        }
        let path = result.root.join(relative);
        if item.attributes & DIRECTORY != 0 {
            fs::create_dir_all(path)?;
            continue;
        }
        fs::create_dir_all(path.parent().context("missing directory")?)?;
        let mut file = fs::File::create_new(path)?;
        let mut offset = 0;
        while offset < item.size {
            ensure!(current(), "clipboard cancelled");
            let len = (item.size - offset).min(FILE_BLOCK as u64) as usize;
            let chunk = inner.read_file(epoch, offer, index as u32, offset, len)?;
            ensure!(
                !chunk.is_empty() && chunk.len() <= len,
                "invalid clipboard block"
            );
            file.write_all(&chunk)?;
            offset += chunk.len() as u64;
        }
        if let Some(ticks) = item.mtime.checked_sub(FILETIME_EPOCH) {
            file.set_modified(
                UNIX_EPOCH + Duration::from_nanos(ticks.checked_mul(100).context("invalid mtime")?),
            )?;
        }
    }
    Ok(result)
}

pub(super) enum Incoming {
    Files(Download),
    Image(Vec<u8>),
    Text(String),
}

fn receive(
    inner: &Inner,
    epoch: u64,
    offer: u32,
    formats: &[Format],
    current: impl Fn() -> bool,
) -> Result<Incoming> {
    if inner.file_allowed()
        && formats.iter().any(|f| {
            f.name.eq_ignore_ascii_case("FileGroupDescriptorW")
                || f.name.eq_ignore_ascii_case("public.file-url")
        })
    {
        return download(inner, epoch, offer, current).map(Incoming::Files);
    }
    if let Some(format) = formats.iter().find(|f| f.name.eq_ignore_ascii_case("PNG")) {
        let png = inner.data(epoch, offer, format)?;
        decode_image(&png, ImageFormat::Png)?;
        return Ok(Incoming::Image(png));
    }
    if let Some(format) = formats.iter().find(|f| matches!(f.id, CF_DIB | CF_DIBV5)) {
        return cf_dib_to_png(&inner.data(epoch, offer, format)?).map(Incoming::Image);
    }
    let format = formats
        .iter()
        .find(|f| f.id == CF_UNICODETEXT)
        .context("没有可同步的剪贴板格式")?;
    let bytes = inner.data(epoch, offer, format)?;
    Ok(Incoming::Text(
        utf16le_to_utf8(&bytes).context("invalid UTF-16")?,
    ))
}

struct Fetch {
    session: Weak<Inner>,
    epoch: u64,
    offer: u32,
    formats: Vec<Format>,
    sequence: u64,
    count: i64,
}

// Waiting for remote data must not block serving a simultaneous peer request.
fn fetch_worker(queue: Receiver<Fetch>, latest: Arc<AtomicU64>) {
    for job in queue {
        let Some(inner) = job.session.upgrade() else {
            continue;
        };
        let current = || latest.load(Ordering::Acquire) == job.sequence && inner.valid(job.epoch);
        if !current() {
            inner.release(job.offer);
            continue;
        }
        let result = receive(&inner, job.epoch, job.offer, &job.formats, current);
        inner.release(job.offer);
        if current()
            && let Err(error) = post(Command::Received(
                job.session.clone(),
                job.epoch,
                job.sequence,
                job.count,
                result,
            ))
        {
            inner.fail(error.to_string());
        }
    }
}

fn run_worker(receiver: Receiver<Command>) {
    let mut sessions: HashMap<u64, Weak<Inner>> = HashMap::new();
    let mut offers = Offers::default();
    let mut last_change_count = pasteboard::change_count();
    let mut paste_files = None;
    let latest = Arc::new(AtomicU64::new(0));
    let (fetch, queue) = sync_channel(16);
    let sequence = latest.clone();
    let worker = std::thread::spawn(move || fetch_worker(queue, sequence));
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
                offers.current.remove(&id);
                offers.reading.retain(|&(sid, _), _| sid != id);
            }
            Ok(Command::Release(id, offer)) => {
                offers.reading.remove(&(id, offer));
                if offers.current.get(&id).is_some_and(|(n, _)| *n == offer) {
                    offers.current.remove(&id);
                }
            }
            Ok(Command::PublishFiles(weak, epoch, files, reply)) => {
                let result = weak
                    .upgrade()
                    .filter(|s| s.valid(epoch) && s.file_allowed())
                    .context("clipboard files unavailable")
                    .and_then(|s| offers.publish(&s, epoch, Published::Files(files), None));
                let _ = reply.send(result.map_err(|e| e.to_string()));
            }
            Ok(Command::Offer(session, epoch, offer, formats, pulled)) => {
                let Some(inner) = session.upgrade() else {
                    continue;
                };
                if !inner.valid(epoch) || !(pulled || inner.auto.load(Ordering::Acquire)) {
                    continue;
                }
                let sequence = latest.fetch_add(1, Ordering::AcqRel) + 1;
                if formats.is_empty() {
                    inner.release(offer);
                    continue;
                }
                let job = Fetch {
                    session,
                    epoch,
                    offer,
                    formats,
                    sequence,
                    count: pasteboard::change_count(),
                };
                if fetch.try_send(job).is_err() {
                    inner.release(offer);
                    inner.fail("剪贴板请求过多".into());
                }
            }
            Ok(Command::Received(weak, epoch, sequence, count, result)) => {
                let Some(inner) = weak.upgrade() else {
                    continue;
                };
                if !inner.valid(epoch)
                    || latest.load(Ordering::Acquire) != sequence
                    || pasteboard::change_count() != count
                {
                    continue;
                }
                let written = match &result {
                    Ok(Incoming::Files(files)) => {
                        inner.file_allowed() && pasteboard::write_file_urls(&files.urls.join("\n"))
                    }
                    Ok(Incoming::Image(png)) => pasteboard::write_image_png(png),
                    Ok(Incoming::Text(text)) => pasteboard::write_text(text),
                    Err(error) => {
                        inner.fail(error.to_string());
                        continue;
                    }
                };
                if written {
                    last_change_count = pasteboard::change_count();
                    paste_files = match result {
                        Ok(Incoming::Files(files)) => Some(files),
                        _ => None,
                    };
                    *lock(&inner.error) = None;
                } else {
                    inner.fail("写入系统剪贴板失败".into());
                }
            }
            Ok(Command::Request(weak, epoch, id, body)) => {
                let Some(inner) = weak.upgrade() else {
                    continue;
                };
                let files = matches!(body, Body::ListFiles(_) | Body::ReadFile(_));
                if let Err(error) = offers.serve(&inner, epoch, id, body) {
                    tracing::debug!(%error, "clipboard request refused");
                    let reason = if files {
                        wire::reason::FILES_UNAVAILABLE
                    } else {
                        wire::reason::FORMAT_UNAVAILABLE
                    };
                    inner.refuse(id, farwing_protocol::peer::error_code::NOT_FOUND, reason);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        let count = pasteboard::change_count();
        if count == last_change_count {
            continue;
        }
        last_change_count = count;
        drop(paste_files.take());
        sessions.retain(|_, weak| weak.strong_count() > 0);
        for inner in sessions.values().filter_map(Weak::upgrade) {
            let epoch = inner.epoch.load(Ordering::Acquire);
            if !inner.valid(epoch)
                || !inner.auto.load(Ordering::Acquire)
                || inner.file_offers.is_some()
            {
                continue;
            }
            let result = Published::current(&inner, epoch).and_then(|source| {
                if pasteboard::change_count() == count {
                    offers.publish(&inner, epoch, source, None)?;
                }
                Ok(())
            });
            if let Err(error) = result {
                inner.fail(error.to_string());
            }
        }
    }
    latest.fetch_add(1, Ordering::AcqRel);
    drop(fetch);
    let _ = worker.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_dib_roundtrip_and_v5() {
        let pixels = image::RgbaImage::from_raw(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 77]).unwrap();
        let mut png = Cursor::new(Vec::new());
        pixels.write_to(&mut png, ImageFormat::Png).unwrap();
        let mut dib = png_to_cf_dib(png.get_ref()).unwrap();
        let check = |dib: &[u8]| {
            let data = cf_dib_to_png(dib).unwrap();
            assert_eq!(
                decode_image(&data, ImageFormat::Png).unwrap().into_rgba8(),
                pixels
            );
        };
        check(&dib);
        assert_eq!(dib[0], 108);
        dib.splice(108..108, [0; 16]);
        dib[0] = 124;
        check(&dib);
        assert!(cf_dib_to_png(&dib[..40]).is_err());
    }

    #[test]
    fn file_offer_serves_bounded_blocks_and_rejects_replacement() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let path = root.join("a.txt");
        fs::write(&path, b"abcdef").unwrap();
        let files = prepare_files(vec![root.clone()], || true).unwrap();
        assert_eq!(files.summary().bytes, 6);
        assert_eq!(files.items[0].item.attributes, DIRECTORY);
        let file = &files.items[1];
        assert!(file.item.path.ends_with("\\a.txt"));
        assert!(file.item.mtime > FILETIME_EPOCH);
        let mut request = wire::ReadFile {
            offset: 1,
            length: 3,
            ..Default::default()
        };
        assert_eq!(file.read(&request).unwrap(), b"bcd");
        request.length = FILE_BLOCK as u32 + 1;
        assert!(file.read(&request).is_err());
        request.length = 3;
        let moved = root.join("other");
        fs::rename(&path, &moved).unwrap();
        std::os::unix::fs::symlink(moved, path).unwrap();
        assert!(file.read(&request).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn text_roundtrip() {
        for text in ["", "hello\r\n", "剪贴板 🦀"] {
            let bytes = utf8_to_utf16le_nul(text);
            assert!(bytes.ends_with(&[0, 0]));
            assert_eq!(utf16le_to_utf8(&bytes).as_deref(), Some(text));
        }
        assert!(utf16le_to_utf8(&[0]).is_none());
        assert!(utf16le_to_utf8(&[0, 0xd8]).is_none());
    }

    #[test]
    fn safe_names_are_relative() {
        assert!(safe_name("目录\\file.txt"));
        for path in [
            "", "../a", "a\\..\\b", "C:\\a", "/tmp", "a//b", "a\nb", "NUL.txt", "foo.",
        ] {
            assert!(!safe_name(path), "{path}");
        }
        assert!(!safe_name(&"a".repeat(260)));
    }
}
