//! macOS display session backed by CoreGraphics active displays.
//! Virtual display creation/super-screen switching is deferred to Phase 3 (`CGVirtualDisplay`).
use super::{Lease, capture};
use crate::features::stream_control::{
    publisher::{ConnectOptions, refuse},
    wire::{DisplayKind, display_reason},
};
use crate::platform::display::topology::{SavedTopology, Target};
use crate::platform::display::{self, DisplayMode, ModeInfo};
use anyhow::{Context, Result, bail, ensure};
use farwing_protocol::peer::error_code;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) fn transfer_preferences(_to_service: bool) -> Result<()> {
    Ok(())
}

enum Change {
    Resolution(u32, u32),
    Scale(u32),
}

impl Change {
    fn matches(&self, mode: ModeInfo) -> bool {
        match *self {
            Self::Resolution(w, h) => (mode.width, mode.height) == (w, h),
            Self::Scale(scale) => mode.scale == scale,
        }
    }

    fn select(&self, current: ModeInfo, modes: impl Iterator<Item = ModeInfo>) -> Option<ModeInfo> {
        modes.filter(|m| self.matches(*m)).min_by_key(|m| {
            let distance = u64::from(m.width.abs_diff(current.width))
                + u64::from(m.height.abs_diff(current.height));
            (
                m.scale != current.scale,
                distance,
                m.hz.abs_diff(current.hz),
            )
        })
    }
}

pub(crate) struct Session {
    lease: Lease,
    closed: AtomicBool,
    users: AtomicUsize,
    prepared: Mutex<Option<capture::Screen>>,
    originals: Mutex<BTreeMap<String, (u32, DisplayMode)>>,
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
            originals: Mutex::new(BTreeMap::new()),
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
        if let Some((_, original)) = super::lock(&self.originals).get(screen.identity.as_ref()?) {
            let mode = original.info();
            return Some((mode.width, mode.height));
        }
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
        self.change_mode(target, Change::Resolution(width, height))
    }

    pub(crate) async fn set_dpi(&self, target: Target, dpi: u32) -> Result<()> {
        self.change_mode(target, Change::Scale(dpi)).map(drop)
    }

    fn change_mode(&self, target: Target, change: Change) -> Result<capture::Screen> {
        // Serialize changes with final release, including the original snapshot.
        let mut originals = super::lock(&self.originals);
        ensure!(
            self.is_open() && self.lease.requested(),
            "display lease expired"
        );
        let find = || {
            capture::screens()?
                .into_iter()
                .find(|s| s.identity.as_deref() == Some(&target.identity))
                .context("display disconnected")
        };
        let screen = find()?;
        let id = display::cg_display_id(&screen).context("invalid display ID")?;
        let current = DisplayMode::current(id)?;
        if change.matches(current.info()) {
            return Ok(screen);
        }
        let modes = display::modes(id);
        let selected = change
            .select(current.info(), modes.keys().copied())
            .ok_or_else(|| refuse(error_code::BAD_REQUEST, display_reason::UNSUPPORTED_MODE))?;
        let first = !originals.contains_key(&target.identity);
        if first {
            originals.insert(target.identity.clone(), (id, current.retained()));
        }
        if let Err(error) = modes[&selected].apply(id) {
            if first {
                originals.remove(&target.identity);
            }
            return Err(error);
        }
        let updated = find()?;
        let mut prepared = super::lock(&self.prepared);
        if prepared
            .as_ref()
            .is_some_and(|s| s.identity == updated.identity)
        {
            *prepared = Some(updated.clone());
        }
        Ok(updated)
    }

    fn restore(&self) -> Result<()> {
        let mut originals = super::lock(&self.originals);
        let mut failures = Vec::new();
        originals.retain(|identity, (id, mode)| {
            if display::identity(*id) != *identity {
                failures.push(format!("{identity} disconnected"));
                return true;
            }
            if let Err(error) = mode.apply(*id) {
                failures.push(error.to_string());
                return true;
            }
            false
        });
        ensure!(
            failures.is_empty(),
            "could not restore displays: {}",
            failures.join(", ")
        );
        Ok(())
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
        if self
            .users
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            == Ok(1)
        {
            self.closed.store(true, Ordering::Release);
            self.restore()?;
            super::lock(&self.prepared).take();
        }
        Ok(())
    }

    pub(crate) async fn rollback_preparation(&self) -> Result<()> {
        super::lock(&self.prepared).take();
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Successful restores were removed by close; retry any that failed.
        if let Err(error) = self.restore() {
            tracing::warn!(%error, "macOS display restoration failed");
        }
    }
}

#[cfg(test)]
mod macos {
    use super::*;

    const CURRENT: ModeInfo = ModeInfo {
        width: 3840,
        height: 2160,
        hz: 60,
        scale: 200,
    };

    #[test]
    fn resolution_prefers_same_scale_then_refresh() {
        let best = ModeInfo {
            width: 2560,
            height: 1440,
            ..CURRENT
        };
        let modes = [
            CURRENT,
            ModeInfo { scale: 100, ..best },
            ModeInfo { hz: 120, ..best },
            best,
        ];
        assert_eq!(
            Change::Resolution(2560, 1440).select(CURRENT, modes.into_iter()),
            Some(best)
        );
        assert_eq!(
            Change::Resolution(1920, 1080).select(CURRENT, modes.into_iter()),
            None
        );
    }

    #[test]
    fn scale_prefers_same_pixel_size_then_nearest_available() {
        let exact = ModeInfo {
            scale: 100,
            ..CURRENT
        };
        let near = ModeInfo {
            width: 3200,
            height: 1800,
            ..exact
        };
        let small = ModeInfo {
            width: 1920,
            height: 1080,
            ..exact
        };
        let modes = [CURRENT, small, near, exact];
        assert_eq!(
            Change::Scale(100).select(CURRENT, modes.into_iter()),
            Some(exact)
        );
        assert_eq!(
            Change::Scale(100).select(CURRENT, modes[..3].iter().copied()),
            Some(near)
        );
        assert_eq!(Change::Scale(150).select(CURRENT, modes.into_iter()), None);
    }
}
