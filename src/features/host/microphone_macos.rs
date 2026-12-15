//! macOS remote microphone facade (virtual microphone driver not yet available on macOS).
use super::Lease;
use anyhow::Result;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Status {
    #[serde(skip)]
    pub policy_generation: u64,
    pub enabled: bool,
    pub active: bool,
    #[serde(default)]
    pub speaker_active: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub routing_error: Option<String>,
    pub underrun_frames: u64,
}

pub(crate) fn refusal(_error: &anyhow::Error) -> (&'static str, &'static str) {
    (
        farwing_protocol::peer::error_code::UNAVAILABLE,
        "macos_virtual_mic_unavailable",
    )
}

#[derive(Clone)]
pub(crate) struct Receiver {
    status: tokio::sync::watch::Sender<Status>,
}

impl Receiver {
    pub fn status(&self) -> tokio::sync::watch::Receiver<Status> {
        self.status.subscribe()
    }

    pub fn transport_lost(&self) {}

    pub fn select_source(&self) -> u64 {
        0
    }

    pub fn receive(&self, _generation: u64, _data: Bytes, _sequence: u16, _timestamp: u32) {}

    pub async fn policy(&self, enabled: bool) -> Result<()> {
        if enabled {
            anyhow::bail!("virtual microphone input is not supported on macOS yet");
        }
        Ok(())
    }

    pub fn set_connected(&self, _connected: bool) {}
}

pub(crate) struct Session {
    receiver: Receiver,
}

impl Session {
    pub fn new(
        _lease: Lease,
        _cancel: CancellationToken,
        _connected: Arc<AtomicBool>,
    ) -> Result<Self> {
        Ok(Self {
            receiver: Receiver {
                status: tokio::sync::watch::channel(Status::default()).0,
            },
        })
    }

    pub fn receiver(&self) -> Receiver {
        self.receiver.clone()
    }

    pub fn close(&mut self) {}
}
