//! macOS per-user secret vault (`0o700` dir, `0o600` files under `local_data_dir()/vault`).
//!
//! macOS's legacy file-based Login Keychain binds item ACLs to the exact code
//! signature (CDHash) of the creating binary. Ad-hoc signed or rebuilt `.app`
//! bundles, CLI binaries, and `launchd` LaunchAgents therefore trigger repeated
//! interactive Keychain password prompts when reading shared device identity
//! and session records. Storing secrets in a strict owner-only (`0o700`/`0o600`)
//! per-profile vault inside `~/Library/Application Support/Farwing/vault`
//! (protected by FileVault and Unix UID isolation, matching OpenSSH/Tailscale)
//! avoids ACL password loops while preserving full `--profile` isolation.
use anyhow::{Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Per-profile vault directory: `~/Library/Application Support/Farwing/[profiles/<p>/]vault`.
pub(crate) fn root() -> Result<PathBuf> {
    Ok(crate::product::local_data_dir()?.join("vault"))
}

/// Windows-only machine-wide service vault flag (always `false` on macOS).
pub(crate) fn applies() -> Result<bool> {
    Ok(false)
}

pub(crate) fn key(service: &str, account: &str) -> String {
    format!("{service}:{account}")
}

fn entry_path_in(dir: &Path, key: &str) -> PathBuf {
    // Encode key safely as hex-escaped filename to prevent any path traversal or '/' issues.
    let mut name = String::with_capacity(key.len() + 8);
    for b in key.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_') {
            name.push(*b as char);
        } else {
            name.push_str(&format!("_{b:02x}"));
        }
    }
    name.push_str(".bin");
    dir.join(name)
}

fn ensure_vault_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("create macOS vault directory {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("chmod 0700 {}", dir.display()))?;
    Ok(())
}

pub(crate) fn read(key: &str) -> Result<Option<Vec<u8>>> {
    read_in(&root()?, key)
}

pub(crate) fn write(key: &str, bytes: Option<&[u8]>) -> Result<()> {
    write_in(&root()?, key, bytes)
}

fn read_in(dir: &Path, key: &str) -> Result<Option<Vec<u8>>> {
    let path = entry_path_in(dir, key);
    match fs::read(&path) {
        Ok(data) => Ok(Some(data)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read vault entry {}", path.display())),
    }
}

fn write_in(dir: &Path, key: &str, bytes: Option<&[u8]>) -> Result<()> {
    let path = entry_path_in(dir, key);
    let Some(bytes) = bytes else {
        match fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(err).with_context(|| format!("remove vault entry {}", path.display()));
            }
        }
    };
    ensure_vault_dir(dir)?;
    let tmp = dir.join(format!(
        ".tmp.{}.{}.bin",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let write_res = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("create temp vault file {}", tmp.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("write temp vault file {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("sync temp vault file {}", tmp.display()))?;
        drop(file);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 0600 {}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt as _;

    #[test]
    fn vault_roundtrip_permissions_and_delete() {
        let dir = std::env::temp_dir().join(format!("farwing-vault-test-{}", uuid::Uuid::new_v4()));
        let k = key("farwing.session", "../device-identity");
        assert_eq!(read_in(&dir, &k).unwrap(), None);

        write_in(&dir, &k, Some(b"secret-ed25519-payload")).unwrap();
        assert_eq!(
            read_in(&dir, &k).unwrap().as_deref(),
            Some(b"secret-ed25519-payload".as_slice())
        );

        let dir_mode = fs::metadata(&dir).unwrap().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "vault dir must be 0700");

        let file_path = entry_path_in(&dir, &k);
        assert_eq!(file_path.parent(), Some(dir.as_path()), "key must not escape vault dir");
        let file_mode = fs::metadata(&file_path).unwrap().mode() & 0o777;
        assert_eq!(file_mode, 0o600, "vault file must be 0600");

        write_in(&dir, &k, None).unwrap();
        assert_eq!(read_in(&dir, &k).unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
