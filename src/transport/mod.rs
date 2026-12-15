//! Transport ownership and module boundaries.

pub(crate) mod outbox;
pub(crate) mod direct;
pub(crate) mod happy_eyeballs;
pub(crate) mod nat;
#[cfg(windows)]
pub mod video_receiver;
pub(crate) mod rsfec;
#[cfg(windows)]
pub mod rtc;
pub(crate) mod rtcp_timing;
#[cfg(windows)]
pub mod signal;
#[cfg(not(windows))]
pub mod signal {
    pub(crate) mod identity;

    pub(crate) fn presence_available(_device_id: &str, _user_id: &str) -> bool {
        false
    }
}
#[cfg(windows)]
pub(crate) mod timing;
pub(crate) mod transfer;
pub(crate) mod fct;
pub(crate) mod fec_policy;

/// HTTP can start before signaling (for example, the release check).
/// Install the same TLS provider before reqwest constructs its configuration.
pub(crate) fn http_client() -> reqwest::ClientBuilder {
    init_tls();
    reqwest::Client::builder()
}

pub(crate) fn init_tls() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}
