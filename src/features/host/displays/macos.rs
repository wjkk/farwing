//! macOS display session backed by CoreGraphics active displays.
//! Virtual display creation/super-screen switching is deferred to Phase 3 (`CGVirtualDisplay`).
use super::{Lease, capture};
use crate::features::stream_control::{
    publisher::{ConnectOptions, refuse},
    wire::{DisplayKind, display_reason},
};
use crate::platform::display::topology::{SavedTopology, Target};
use anyhow::{Context, Result, bail, ensure};
use farwing_protocol::peer::error_code;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) fn transfer_preferences(_to_service: bool) -> Result<()> {
    Ok(())
}

pub(crate) struct Session {
    lease: Lease,
    closed: AtomicBool,
    users: AtomicUsize,
    prepared: Mutex<Option<capture::Screen>>,
}

impl Session {
    pub(crate) fn new(lease: Lease, remote: &str) -> Result<Arc<Self>> {
        ensure!(
            !lease.display_scope().is_empty() && lease.requested(),
            "{}",
            crate::i18n::t().features.screen_lease_unavailable
        );
        ensure!(
            remote.len() <= 256,
            "{}",
            crate::i18n::t().features.screen_controller_id_invalid
        );
        Ok(Arc::new(Self {
            lease,
            closed: AtomicBool::new(false),
            users: AtomicUsize::new(1),
            prepared: Mutex::new(None),
        }))
    }

    pub(crate) async fn prepare(&self, _options: ConnectOptions) -> Result<capture::Screen> {
        ensure!(
            self.lease.requested() && !self.closed.load(Ordering::Acquire),
            "{}",
            crate::i18n::t().features.screen_lease_unavailable
        );
        if let Some(existing) = super::lock(&self.prepared).clone() {
            return Ok(existing);
        }
        let screens = capture::screens()?;
        let selected = screens
            .iter()
            .find(|s| s.primary)
            .or_else(|| screens.first())
            .cloned()
            .context("no active macOS display available")?;
        *super::lock(&self.prepared) = Some(selected.clone());
        Ok(selected)
    }

    pub(crate) fn initial_size(&self, screen: &capture::Screen) -> Option<(u32, u32)> {
        Some((screen.width, screen.height))
    }

    pub(crate) fn annotate(
        &self,
        _screen: &mut capture::Screen,
        _target: &mut Option<Target>,
    ) -> Result<DisplayKind> {
        Ok(DisplayKind::Physical)
    }

    pub(crate) fn owns(&self, _identity: &str) -> bool {
        false
    }

    pub(crate) fn observe_layout(&self, _current: &SavedTopology) -> Result<()> {
        Ok(())
    }

    pub(crate) async fn create(
        &self,
        caller: &Lease,
        _size: (u32, u32),
        _scale: u32,
    ) -> Result<capture::Screen> {
        if !caller.display_expansion_allowed() {
            return Err(refuse(error_code::FORBIDDEN, display_reason::NOT_ALLOWED));
        }
        Err(refuse(error_code::UNAVAILABLE, display_reason::UNSUPPORTED_MODE))
    }

    pub(crate) async fn remove(&self, _identity: String) -> Result<()> {
        bail!("virtual displays are not supported on macOS yet")
    }

    pub(crate) async fn ensure_fallback(
        &self,
        _previous: capture::Screen,
    ) -> Result<Option<capture::Screen>> {
        Ok(None)
    }

    pub(crate) fn fallback_screen(&self) -> Result<Option<capture::Screen>> {
        Ok(None)
    }

    pub(crate) fn allows_fallback_retirement(&self) -> bool {
        false
    }

    pub(crate) async fn retire_fallback(&self, _replacement: String) -> Result<bool> {
        Ok(false)
    }

    pub(crate) async fn enter_super(
        &self,
        _width: u32,
        _height: u32,
        _dpi: u32,
    ) -> Result<capture::Screen> {
        Err(refuse(error_code::UNAVAILABLE, display_reason::UNSUPPORTED_MODE))
    }

    pub(crate) async fn quit_super(&self) -> Result<()> {
        Ok(())
    }

    pub(crate) async fn set_resolution(
        &self,
        target: Target,
        width: u32,
        height: u32,
    ) -> Result<capture::Screen> {
        let screens = capture::screens()?;
        if let Some(current) = screens.into_iter().find(|s| {
            s.identity.as_deref() == Some(target.identity.as_str())
                || s.device_name == target.source
        }) && (current.width, current.height) == (width, height)
        {
            return Ok(current);
        }
        bail!("changing physical display resolution is not supported on macOS yet")
    }

    pub(crate) async fn set_dpi(&self, _target: Target, _dpi: u32) -> Result<()> {
        bail!("changing display scaling is not supported on macOS yet")
    }

    pub(crate) fn attach(self: &Arc<Self>) -> Option<Arc<Self>> {
        let mut current = self.users.load(Ordering::Acquire);
        loop {
            if current == 0 || self.closed.load(Ordering::Acquire) {
                return None;
            }
            match self.users.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Arc::clone(self)),
                Err(next) => current = next,
            }
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    pub(crate) async fn close(&self) -> Result<()> {
        if self.users.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.closed.store(true, Ordering::Release);
            super::lock(&self.prepared).take();
        }
        Ok(())
    }

    pub(crate) async fn rollback_preparation(&self) -> Result<()> {
        super::lock(&self.prepared).take();
        Ok(())
    }
}
