//! Local and service execution share the same engine and ownership contract.
#[cfg(windows)]
use super::broker::Remote;
use super::{
    engine::{Engine, Geometry},
    wire::Event,
};
use crate::i18n::t;
use anyhow::Result;

/// The service's input agent (`broker`), or this process's own unprivileged
/// engine when no service runs (no secure desktop, no Ctrl+Alt+Del).
pub(super) enum Backend {
    Local(Engine),
    #[cfg(windows)]
    Service(Remote),
}
impl Backend {
    /// The background host, like the portable host, injects through the
    /// service's input agent.
    pub fn new(require_service: bool, permitted: impl Fn() -> bool) -> Result<Self> {
        #[cfg(windows)]
        {
            Ok(match Remote::connect(permitted)? {
                Some(remote) => Self::Service(remote),
                None => {
                    anyhow::ensure!(
                        !require_service,
                        "{}",
                        t().features.input_service_not_restored
                    );
                    Self::Local(Engine::new(false, std::process::id(), false)?)
                }
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (require_service, permitted);
            Ok(Self::Local(Engine::new(false, std::process::id(), false)?))
        }
    }
    pub fn service(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self, Self::Service(_))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    pub fn healthy(&self) -> bool {
        match self {
            Self::Local(_) => true,
            #[cfg(windows)]
            Self::Service(remote) => remote.healthy(),
        }
    }
    pub fn backend(&self) -> &str {
        match self {
            Self::Local(e) => e.backend(),
            #[cfg(windows)]
            Self::Service(e) => e.backend(),
        }
    }
    /// `hold` is the owner's held-key timeout.
    pub fn apply(
        &mut self,
        events: Vec<Event>,
        geometry: Geometry,
        hold: std::time::Duration,
        permitted: impl Fn() -> bool,
    ) -> Result<()> {
        match self {
            Self::Local(e) => {
                e.hold_timeout(hold);
                for event in events {
                    e.apply(event, geometry.clone(), &permitted)?;
                    anyhow::ensure!(!e.take_sas(), "{}", t().features.input_sas_needs_service);
                }
                Ok(())
            }
            #[cfg(windows)]
            Self::Service(e) => e.apply(events, geometry, hold, permitted),
        }
    }
    pub fn release(&mut self) -> Result<()> {
        match self {
            Self::Local(e) => e.release(),
            #[cfg(windows)]
            Self::Service(e) => e.release(),
        }
    }
    pub fn synchronize(&mut self, geometry: Geometry) -> Result<()> {
        match self {
            Self::Local(e) => e.synchronize(geometry),
            #[cfg(windows)]
            Self::Service(e) => e.synchronize(geometry),
        }
    }
    pub fn tick(&mut self) -> Result<()> {
        match self {
            Self::Local(e) => e.tick(),
            #[cfg(windows)]
            Self::Service(e) => e.tick(),
        }
    }
}
