//! Session ownership and module boundaries.

#[cfg(windows)]
pub mod controller;
pub(crate) mod device_session;
pub(crate) mod host_client;
pub(crate) mod presence;
pub(crate) mod reconnect;
#[cfg(windows)]
pub(crate) mod startup;

pub(crate) mod negotiation;
