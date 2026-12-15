//! Shared account records in portable and explicitly installed modes.
use crate::platform::vault;
use keyring::{Entry, Error};

pub(crate) struct SecretEntry {
    local: Entry,
    #[cfg(windows)]
    key: String,
}
#[cfg(windows)]
fn failure(error: anyhow::Error) -> Error {
    Error::PlatformFailure(Box::new(std::io::Error::other(error.to_string())))
}
impl SecretEntry {
    pub fn new(service: &str, account: &str) -> Result<Self, Error> {
        #[cfg(not(windows))]
        let _ = vault::key(service, account);
        Ok(Self {
            local: Entry::new(service, account)?,
            #[cfg(windows)]
            key: vault::key(service, account),
        })
    }
    pub fn get_secret(&self) -> Result<Vec<u8>, Error> {
        #[cfg(windows)]
        if vault::applies().map_err(failure)? {
            return vault::read(&self.key)
                .map_err(failure)?
                .ok_or(Error::NoEntry);
        }
        self.local.get_secret()
    }
    pub fn set_secret(&self, bytes: &[u8]) -> Result<(), Error> {
        #[cfg(windows)]
        if vault::applies().map_err(failure)? {
            return vault::write(&self.key, Some(bytes)).map_err(failure);
        }
        self.local.set_secret(bytes)
    }
    pub fn delete_credential(&self) -> Result<(), Error> {
        #[cfg(windows)]
        if vault::applies().map_err(failure)? {
            return vault::write(&self.key, None).map_err(failure);
        }
        self.local.delete_credential()
    }
    pub(crate) fn enroll(&self) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            match self.local.get_secret() {
                Ok(bytes) => vault::write(&self.key, Some(&bytes)),
                Err(Error::NoEntry) => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
        #[cfg(not(windows))]
        {
            Ok(())
        }
    }
    pub(crate) fn restore_portable(&self) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            match vault::read(&self.key)? {
                Some(bytes) => self.local.set_secret(&bytes)?,
                None => match self.local.delete_credential() {
                    Ok(()) | Err(Error::NoEntry) => (),
                    Err(e) => return Err(e.into()),
                },
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    pub(crate) fn clear_portable(&self) -> anyhow::Result<()> {
        match self.local.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
