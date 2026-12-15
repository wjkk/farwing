//! macOS in-process clipboard agent driving `features::clipboard::Clipboard` (`NSPasteboard`).
use super::{Settings, Status};
use crate::features::clipboard::Clipboard;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostPolicy {
    pub token: u64,
    pub enabled: bool,
    pub screens: Vec<crate::media::capture::Screen>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Outbound {
    pub revision: u64,
    pub native: bool,
    pub bulk: bool,
    pub data: Vec<u8>,
}

pub(super) struct Backend {
    clipboard: Clipboard,
    revision: Arc<Mutex<u64>>,
    status: Arc<Mutex<Status>>,
    output: tokio::sync::Mutex<mpsc::Receiver<Outbound>>,
    pump: tokio::task::JoinHandle<()>,
}

impl Backend {
    pub async fn new(stop: CancellationToken) -> Result<Self> {
        let clipboard = Clipboard::new();
        clipboard.host_role();
        let revision = Arc::new(Mutex::new(0u64));
        let status = Arc::new(Mutex::new(Status::default()));
        let (tx, rx) = mpsc::channel(32);

        let rev = Arc::clone(&revision);
        let st = Arc::clone(&status);
        let cb = clipboard.clone();
        let sender_task = clipboard.sender(move |_epoch, data| {
            let tx = tx.clone();
            let rev = Arc::clone(&rev);
            let st = Arc::clone(&st);
            let cb = cb.clone();
            async move {
                let snap = cb.snapshot();
                *super::super::lock(&st) = Status {
                    active: snap.active,
                    files: snap.files,
                    error: snap.error,
                    dragging: false,
                };
                let bulk = crate::features::clipboard::is_bulk(&data);
                let r = *super::super::lock(&rev);
                tx.send(Outbound {
                    revision: r,
                    native: false,
                    bulk,
                    data,
                })
                .await
                .map_err(|_| anyhow::anyhow!("clipboard outbound closed"))
            }
        });

        let pump = tokio::spawn(async move {
            tokio::select! {
                _ = stop.cancelled() => {},
                _ = sender_task => {},
            }
        });

        Ok(Self {
            clipboard,
            revision,
            status,
            output: tokio::sync::Mutex::new(rx),
            pump,
        })
    }

    pub fn policy(&self, settings: Settings, pull: Settings, _drag: HostPolicy) {
        let auto = settings.enabled;
        let enabled = settings.enabled || pull.enabled;
        let files = false;
        let changed = {
            let snap = self.clipboard.snapshot();
            snap.enabled != enabled || snap.auto != auto
        };
        if changed {
            let mut r = super::super::lock(&self.revision);
            *r = r.wrapping_add(1);
        }
        self.clipboard.policy(enabled, auto, files);
        let snap = self.clipboard.snapshot();
        *super::super::lock(&self.status) = Status {
            active: snap.active,
            files: snap.files,
            error: snap.error,
            dragging: false,
        };
    }

    pub fn status(&self) -> Status {
        super::super::lock(&self.status).clone()
    }

    pub fn receive(&self, data: Vec<u8>) -> Result<()> {
        let _ = self.clipboard.receive(&data)?;
        Ok(())
    }

    pub async fn next(&self) -> Option<Outbound> {
        let mut output = self.output.lock().await;
        output.recv().await
    }

    pub async fn close(self) {
        self.clipboard.suspend();
        self.pump.abort();
        let _ = self.pump.await;
    }
}
