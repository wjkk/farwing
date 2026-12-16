//! Cross-process single-owner reservation using advisory POSIX `flock`.
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

pub(crate) struct Reservation {
    _file: File,
}

fn lock_path(name: &str) -> Result<PathBuf> {
    let dir = crate::product::local_data_dir()?.join("locks");
    std::fs::create_dir_all(&dir)?;
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
        .collect();
    Ok(dir.join(format!("{safe}.lock")))
}

impl Reservation {
    /// Try to acquire a non-blocking process-wide lock for `name`.
    /// Returns `Ok(None)` if another process currently holds it.
    pub(crate) fn try_acquire(name: &str) -> Result<Option<Self>> {
        let path = lock_path(name)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("open lock file {}", path.display()))?;
        // SAFETY: file descriptor is valid for the lifetime of `file`.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            Ok(Some(Self { _file: file }))
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                Ok(None)
            } else {
                Err(err).with_context(|| format!("flock {}", path.display()))
            }
        }
    }
}

pub(crate) async fn reserve(
    key: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Option<Reservation>> {
    let name = format!("Presence.{key}");
    loop {
        if let Some(lock) = Reservation::try_acquire(&name)? {
            return Ok(Some(lock));
        }
        tokio::select! {
            _ = cancel.cancelled() => return Ok(None),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_reservation_blocks_second_acquire_until_dropped() {
        let name = format!("test-lock-{}", uuid::Uuid::new_v4().simple());
        let first = Reservation::try_acquire(&name).unwrap();
        assert!(first.is_some());
        let second = Reservation::try_acquire(&name).unwrap();
        assert!(second.is_none());
        drop(first);
        let third = Reservation::try_acquire(&name).unwrap();
        assert!(third.is_some());
        let _ = std::fs::remove_file(lock_path(&name).unwrap());
    }
}
