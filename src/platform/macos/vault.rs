//! macOS credential vault facade.
//!
//! macOS stores per-user credentials directly in the login Keychain via
//! `keyring::Entry`, so the Windows machine-wide DPAPI service vault does not
//! apply until a privileged LaunchDaemon host mode is introduced.
use anyhow::Result;
use std::path::PathBuf;

/// `/Library/Application Support/Farwing/host`.
pub(crate) fn root() -> Result<PathBuf> {
    Ok(crate::product::program_data_dir()?.join("host"))
}

pub(crate) fn applies() -> Result<bool> {
    Ok(false)
}

pub(crate) fn key(service: &str, account: &str) -> String {
    format!("{service}:{account}")
}
