//! macOS file-transfer host executor facade (reports unavailable until macOS filesystem agent is added).
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct Backend {
    pub notices: notices::Journal,
    pub input: mpsc::Sender<(u64, Vec<u8>)>,
    pub ready: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    pub output: mpsc::Receiver<(u64, Packet)>,
    worker: tokio::task::JoinHandle<()>,
}

impl Backend {
    pub fn new(_scope: String, stop: CancellationToken) -> Result<Self> {
        let (input, mut rx) = mpsc::channel::<(u64, Vec<u8>)>(32);
        let (tx, output) = mpsc::channel::<(u64, Packet)>(32);
        let ready = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let notices = notices::Journal::default();
        let worker = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    item = rx.recv() => {
                        let Some((rev, bytes)) = item else { break; };
                        let failure = Failure::new(
                            code::DENIED,
                            "file transfer host is not enabled on macOS yet",
                        );
                        for packet in reject(&bytes, &failure) {
                            let _ = tx.send((rev, packet)).await;
                        }
                    }
                }
            }
        });
        Ok(Self {
            notices,
            input,
            ready,
            error,
            output,
            worker,
        })
    }

    pub fn policy(&self, _enabled: bool, _capabilities: Capabilities) -> u64 {
        self.ready.store(false, Ordering::Release);
        0
    }

    pub fn notify(&self) {}

    pub async fn close(self) -> Vec<notices::Notice> {
        self.worker.abort();
        let _ = self.worker.await;
        self.notices.take()
    }
}
