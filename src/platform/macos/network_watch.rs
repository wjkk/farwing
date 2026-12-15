//! Network change watcher facade for macOS.
//!
//! `transport::nat::discovery` uses `Changes` to coalesce OS interface/route
//! change notifications and falls back cleanly to periodic refresh if the
//! watcher is not active.
use anyhow::{Result, bail};
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct Changes {
    pub notify: Notify,
}

pub(crate) struct Watcher;

impl Watcher {
    pub(crate) fn new(_changes: Arc<Changes>) -> Result<Self> {
        bail!("macOS SCDynamicStore network watcher not yet implemented")
    }
}
