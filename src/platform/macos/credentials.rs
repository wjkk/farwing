//! Per-profile credentials shared by the app and its LaunchAgent.
use super::vault;
use anyhow::Context;
pub(crate) use super::console::read_hidden;
pub(crate) use crate::product::local_data_dir as server_directory;
pub(crate) use keyring_core::Error as CredentialError;
#[cfg(feature = "controller")]
pub(crate) use SecretEntry as UserEntry;

pub(crate) struct SecretEntry {
    key: String,
}

fn failure(error: anyhow::Error) -> CredentialError {
    CredentialError::PlatformFailure(Box::new(std::io::Error::other(error.to_string())))
}

impl SecretEntry {
    pub fn new(service: &str, account: &str) -> Result<Self, CredentialError> {
        Ok(Self { key: vault::key(service, account) })
    }

    pub fn get_secret(&self) -> Result<Vec<u8>, CredentialError> {
        vault::read(&self.key).map_err(failure)?.ok_or(CredentialError::NoEntry)
    }

    pub fn set_secret(&self, bytes: &[u8]) -> Result<(), CredentialError> {
        vault::write(&self.key, Some(bytes)).map_err(failure)
    }

    pub fn delete_credential(&self) -> Result<(), CredentialError> {
        vault::write(&self.key, None).map_err(failure)
    }
}

#[cfg(feature = "host")]
pub(crate) fn host_settings_path(name: &str) -> anyhow::Result<std::path::PathBuf> {
    crate::storage::path(std::path::Path::new("host").join(name))
}

pub(crate) fn credential_store_lock(filename: &str) -> anyhow::Result<std::fs::File> {
    let directory = crate::product::local_data_dir()?.join("locks");
    std::fs::create_dir_all(&directory).context("create session coordination directory")?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);

    let lock = options
        .open(directory.join(filename))
        .context("open session coordination lock")?;
    lock.lock().context("lock session credential transaction")?;
    Ok(lock)
}
