//! macOS desktop audio loopback hub fed by ScreenCaptureKit 48 kHz stereo PCM.
use crate::media::audio::sender::BLOCK;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

pub(crate) type Samples = Arc<dyn Fn([f32; BLOCK * 2], Instant) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Leave {
    Nothing,
    Calls,
    Process(u32),
}

#[derive(Clone, Debug)]
pub(crate) struct Endpoint {
    pub id: String,
    name: String,
}

impl Endpoint {
    pub fn name(&self) -> String {
        self.name.clone()
    }
}

#[derive(Default)]
pub(crate) struct Change {
    pub refresh: bool,
    pub rebuild: bool,
}

pub(crate) struct Devices;

impl Devices {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    pub fn changes(&self, _selected: Option<&str>) -> Change {
        Change::default()
    }

    pub fn endpoint(&self, selected: Option<&str>) -> Result<Option<Endpoint>> {
        let default = Endpoint {
            id: "macos-system-audio".to_owned(),
            name: "macOS System Audio (ScreenCaptureKit)".to_owned(),
        };
        match selected {
            None => Ok(Some(default)),
            Some(id) if id == default.id => Ok(Some(default)),
            Some(_) => Ok(Some(default)),
        }
    }

    #[allow(dead_code)]
    pub fn list(&self) -> Result<Vec<Endpoint>> {
        Ok(vec![Endpoint {
            id: "macos-system-audio".to_owned(),
            name: "macOS System Audio (ScreenCaptureKit)".to_owned(),
        }])
    }
}

struct Subscriber {
    callback: Samples,
    producing: Arc<AtomicBool>,
}

struct Hub {
    next_id: AtomicU64,
    subscribers: Mutex<HashMap<u64, Subscriber>>,
    pending: Mutex<Vec<f32>>,
}

static HUB: LazyLock<Hub> = LazyLock::new(|| Hub {
    next_id: AtomicU64::new(1),
    subscribers: Mutex::new(HashMap::new()),
    pending: Mutex::new(Vec::with_capacity(BLOCK * 4)),
});

/// Push interleaved 48 kHz stereo `f32` PCM captured by ScreenCaptureKit into active subscribers.
pub(crate) fn publish_pcm(interleaved_stereo: &[f32], at: Instant) {
    if interleaved_stereo.is_empty() {
        return;
    }
    let subscribers: Vec<(Samples, Arc<AtomicBool>)> = {
        let guard = HUB
            .subscribers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_empty() {
            return;
        }
        guard
            .values()
            .map(|s| (Arc::clone(&s.callback), Arc::clone(&s.producing)))
            .collect()
    };

    let mut pending = HUB
        .pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    pending.extend_from_slice(interleaved_stereo);
    let chunk_len = BLOCK * 2;
    while pending.len() >= chunk_len {
        let mut block = [0f32; BLOCK * 2];
        block.copy_from_slice(&pending[..chunk_len]);
        pending.drain(..chunk_len);
        for (cb, producing) in &subscribers {
            producing.store(true, Ordering::Release);
            cb(block, at);
        }
    }
}

pub(crate) struct Subscription {
    id: u64,
    producing: Arc<AtomicBool>,
}

impl Subscription {
    pub(crate) fn producing(&self) -> bool {
        self.producing.load(Ordering::Acquire)
    }

    pub(crate) fn poll(&mut self) -> Result<()> {
        Ok(())
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut guard = HUB
            .subscribers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&self.id);
    }
}

pub(crate) fn subscribe(
    _endpoint: &Endpoint,
    _leave: Leave,
    samples: Samples,
) -> Result<Subscription> {
    let id = HUB.next_id.fetch_add(1, Ordering::AcqRel);
    let producing = Arc::new(AtomicBool::new(false));
    HUB.subscribers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            id,
            Subscriber {
                callback: samples,
                producing: Arc::clone(&producing),
            },
        );
    Ok(Subscription { id, producing })
}
