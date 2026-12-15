//! Session ownership and module boundaries.

#[cfg(windows)]
pub mod controller;
pub(crate) mod device_session;
#[cfg(windows)]
pub(crate) mod host_client;
#[cfg(windows)]
pub(crate) mod presence;
pub(crate) mod reconnect;
#[cfg(windows)]
pub(crate) mod startup;

#[cfg(windows)]
pub(crate) mod negotiation;
