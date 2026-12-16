//! macOS device facts, hardware identity and LAN IPv4 discovery.
use crate::i18n::t;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::net::Ipv4Addr;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hardware {
    pub name: String,
    pub system_uuid: String,
    pub machine_guid: String,
    pub os: String,
    pub base_board: String,
    pub cpu: String,
    pub video: Vec<String>,
    pub mac: String,
    pub memory: i64,
    pub screen: String,
    pub errors: Vec<String>,
}

pub(crate) fn computer_name() -> Result<String> {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most buf.len() bytes into buf.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    ensure!(rc == 0, "gethostname failed: {}", std::io::Error::last_os_error());
    buf[buf.len() - 1] = 0;
    let raw = CStr::from_bytes_until_nul(&buf)
        .context("hostname not NUL-terminated")?
        .to_string_lossy()
        .trim()
        .to_owned();
    let trimmed = raw.strip_suffix(".local").unwrap_or(&raw).trim().to_owned();
    ensure!(!trimmed.is_empty(), "{}", t().system.profile_identity_missing);
    Ok(trimmed)
}

fn sysctl_string(name: &str) -> Result<String> {
    let cname = CString::new(name)?;
    let mut size: usize = 0;
    // SAFETY: query required buffer length for a read-only sysctl string.
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    ensure!(rc == 0 && size > 0 && size <= 65536, "sysctlbyname({name}) size failed");
    let mut buf = vec![0u8; size];
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    ensure!(rc == 0, "sysctlbyname({name}) read failed");
    let end = buf.iter().position(|&b| b == 0).unwrap_or(size.min(buf.len()));
    Ok(String::from_utf8_lossy(&buf[..end]).trim().to_owned())
}

fn sysctl_u64(name: &str) -> Result<u64> {
    let cname = CString::new(name)?;
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: read a 64-bit integer sysctl into aligned stack storage.
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            (&mut value as *mut u64).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    ensure!(rc == 0 && size == std::mem::size_of::<u64>(), "sysctlbyname({name}) u64 failed");
    Ok(value)
}

fn host_uuid() -> Result<String> {
    let mut id = [0u8; 16];
    let timeout = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    // SAFETY: gethostuuid fills a 16-byte hardware UUID buffer.
    let rc = unsafe { libc::gethostuuid(id.as_mut_ptr(), &timeout) };
    ensure!(rc == 0, "gethostuuid failed: {}", std::io::Error::last_os_error());
    Ok(uuid::Uuid::from_bytes(id).hyphenated().to_string())
}

fn main_screen_resolution() -> String {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayPixelsWide(display: u32) -> usize;
        fn CGDisplayPixelsHigh(display: u32) -> usize;
    }
    // SAFETY: read-only CoreGraphics queries on the main display ID.
    unsafe {
        let id = CGMainDisplayID();
        if id == 0 {
            return String::new();
        }
        let w = CGDisplayPixelsWide(id);
        let h = CGDisplayPixelsHigh(id);
        if w > 0 && h > 0 {
            format!("{w}x{h}")
        } else {
            String::new()
        }
    }
}

fn is_physical_lan_interface(name: &str) -> bool {
    name.starts_with("en")
        && name[2..].bytes().all(|b| b.is_ascii_digit())
        && name.len() > 2
}

/// Primary Ethernet/Wi-Fi MAC address (`en0` preferred).
fn primary_mac() -> Result<String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a linked list freed by freeifaddrs below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        anyhow::bail!("getifaddrs failed: {}", std::io::Error::last_os_error());
    }
    let mut candidates: Vec<(String, String)> = Vec::new();
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: cur is a valid node in the list returned by getifaddrs.
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let flags = ifa.ifa_flags as i32;
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_LINK
                && (flags & libc::IFF_LOOPBACK) == 0
                && is_physical_lan_interface(&name)
            {
                let sdl = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_dl>()) };
                let nlen = sdl.sdl_nlen as usize;
                let alen = sdl.sdl_alen as usize;
                if alen == 6 && nlen + alen <= sdl.sdl_data.len() {
                    let bytes = &sdl.sdl_data[nlen..nlen + alen];
                    let mac = format!(
                        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                        bytes[0] as u8,
                        bytes[1] as u8,
                        bytes[2] as u8,
                        bytes[3] as u8,
                        bytes[4] as u8,
                        bytes[5] as u8
                    );
                    if mac != "00:00:00:00:00:00" {
                        candidates.push((name, mac));
                    }
                }
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(candidates.into_iter().next().map(|(_, mac)| mac).unwrap_or_default())
}

/// Active Ethernet / Wi-Fi IPv4 addresses on this machine's LAN, excluding
/// loopback, link-local, and point-to-point tunnel interfaces.
pub(crate) fn lan_ipv4_addresses() -> Vec<Ipv4Addr> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Vec::new();
    }
    let mut addresses = Vec::new();
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: cur is a valid node in the list returned by getifaddrs.
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let flags = ifa.ifa_flags as i32;
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            let up = (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_RUNNING) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && (flags & libc::IFF_POINTOPOINT) == 0;
            if up && family == libc::AF_INET && is_physical_lan_interface(&name) {
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_link_local() && !addresses.contains(&ip) {
                    addresses.push(ip);
                }
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    addresses
}

impl Hardware {
    pub(crate) fn profile(&self) -> crate::platform::DeviceProfile {
        crate::platform::DeviceProfile {
            platform: crate::product::PLATFORM,
            name: self.name.clone(),
            os: self.os.clone(),
            hardware: Some(farwing_protocol::api::HardwareInfo {
                cpu: self.cpu.clone(),
                base_board: self.base_board.clone(),
                video: self.video.clone(),
                // Local diagnostics use MiB, registration uses bytes.
                memory: self.memory.saturating_mul(1024 * 1024),
                screen: self.screen.clone(),
                mac: self.mac.clone(),
            }),
        }
    }

    pub fn read() -> Result<Self> {
        let uuid = host_uuid()?;
        let mut value = Self {
            name: computer_name()?,
            system_uuid: uuid.clone(),
            machine_guid: uuid,
            ..Self::default()
        };
        ensure!(
            !value.name.is_empty() && !value.machine_guid.is_empty(),
            "{}",
            t().system.profile_identity_missing
        );
        let mut field = |label: &str, result: Result<String>| match result {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
                value.errors.push((t().system.profile_not_provided)(label));
                String::new()
            }
            Err(e) => {
                value.errors.push((t().system.profile_field_failed)(label, &format!("{e:#}")));
                String::new()
            }
        };
        value.cpu = field(t().system.profile_cpu, sysctl_string("machdep.cpu.brand_string"));
        value.base_board = field(t().system.profile_base_board, sysctl_string("hw.model"));
        value.os = field(
            t().system.profile_os,
            (|| {
                let ver = sysctl_string("kern.osproductversion")?;
                let build = sysctl_string("kern.osversion")?;
                Ok(format!("macOS {ver} · Build {build}"))
            })(),
        );
        value.mac = field(t().system.profile_mac, primary_mac());
        if !value.cpu.is_empty() && value.cpu.contains("Apple") {
            value.video.push(format!("{} GPU", value.cpu));
        }
        match sysctl_u64("hw.memsize") {
            Ok(bytes) => value.memory = (bytes / (1024 * 1024)) as i64,
            Err(e) => value.errors.push((t().system.profile_field_failed)(
                t().system.profile_memory,
                &format!("{e:#}"),
            )),
        }
        value.screen = main_screen_resolution();
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_macos_hardware_and_computer_name() {
        let hw = Hardware::read().expect("Hardware::read should succeed on macOS");
        assert!(!hw.name.is_empty());
        assert_eq!(hw.system_uuid.len(), 36);
        assert!(hw.os.starts_with("macOS "), "unexpected os: {}", hw.os);
        assert!(!hw.cpu.is_empty());
        assert!(hw.memory > 0);
    }

    #[test]
    fn interface_filter_matches_en_interfaces_only() {
        assert!(is_physical_lan_interface("en0"));
        assert!(is_physical_lan_interface("en12"));
        assert!(!is_physical_lan_interface("lo0"));
        assert!(!is_physical_lan_interface("utun3"));
        assert!(!is_physical_lan_interface("awdl0"));
        assert!(!is_physical_lan_interface("en"));
    }
}
