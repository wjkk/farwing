//! macOS WoL adapter and local magic-packet delivery.
use crate::features::wol as packet;
pub(crate) mod setup {
    use crate::session::host_client::HostClient;
    use anyhow::Result;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub(crate) struct AdapterKey {
        pub id: String,
    }

    #[derive(Clone, Default, Serialize, Deserialize)]
    pub(crate) struct Adapter {
        pub key: AdapterKey,
        pub name: String,
    }

    #[derive(Clone, Default, Serialize, Deserialize)]
    pub(crate) struct Status {
        pub busy: bool,
        pub checked: bool,
        pub enabled: Option<bool>,
        pub adapters: Vec<Adapter>,
        pub default_index: Option<u32>,
        pub unattended: bool,
        pub message: String,
        pub error: Option<String>,
    }

    #[derive(Clone, Serialize, Deserialize)]
    pub(crate) enum Action {
        Check,
        Configure(AdapterKey),
        Enable {
            adapter: AdapterKey,
            confirmed: bool,
        },
        Disable,
    }

    #[derive(Clone, Default)]
    pub(crate) struct Handle;

    impl Handle {
        pub fn enabled(&self) -> bool {
            false
        }
        pub fn act(&self, _action: Action) -> Result<()> {
            anyhow::bail!("WoL adapter configuration is not supported on macOS")
        }
    }

    pub(crate) struct Running;
    impl Running {
        pub fn start(_client: HostClient) -> Option<Self> {
            None
        }
    }
}

use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_protocol::api::WolTarget;
use packet::LanInfo;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Status {
    pub message: String,
    pub error: Option<String>,
    pub interface_name: Option<String>,
    pub network: Option<LanInfo>,
    pub support_wol: Option<bool>,
    pub registered_at: Option<i64>,
    pub last_sent_at: Option<i64>,
    pub packets_sent: u64,
    pub skipped: u64,
    pub reporting: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Handle;

impl Handle {
    pub fn revision(&self) -> u64 {
        0
    }
    pub fn change(&self) {}
    pub fn refresh(&self) {}
    pub fn online(&self, _value: bool) {}
    pub fn push(
        &self,
        _push: &farwing_protocol::realtime::Envelope,
        _room: &CancellationToken,
    ) -> bool {
        false
    }
}

pub(crate) struct Running;
impl Running {
    pub fn start(_client: HostClient) -> Option<Self> {
        None
    }
}

fn local_target(mac: &str, network: Option<(Ipv4Addr, u8)>) -> Result<packet::Target> {
    let mac = mac.trim();
    if let Some((ip, prefix)) = network {
        anyhow::ensure!((1..=30).contains(&prefix), "Expected IPv4 prefix 1–30");
        return packet::Target::from_wire(&WolTarget {
            mac: mac.into(),
            inner_ip: ip.to_string(),
            subnet_mask: packet::mask(prefix).to_string(),
        });
    }
    // Without a subnet, /0 yields only the limited broadcast address.
    Ok(packet::Target {
        mac: packet::mac(mac)?,
        ip: Ipv4Addr::UNSPECIFIED,
        prefix: 0,
    })
}

pub(crate) async fn send_magic_packet(
    mac_str: &str,
    ip_and_mask: Option<(Ipv4Addr, u8)>,
) -> Result<u32> {
    packet::send(local_target(mac_str, ip_and_mask)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use packet::destinations;

    #[test]
    fn magic_packet_has_sync_and_sixteen_mac_copies() {
        for mac in ["02:ab:CD:12:34:56", "02-AB-CD-12-34-56", "02abcd123456"] {
            let data = local_target(mac, None).unwrap().packet();
            assert_eq!(data.len(), 102);
            assert_eq!(&data[..6], &[0xff; 6]);
            for chunk in data[6..].chunks_exact(6) {
                assert_eq!(chunk, [2, 0xab, 0xcd, 0x12, 0x34, 0x56]);
            }
        }
    }

    #[test]
    fn rejects_invalid_mac_and_subnet() {
        for mac in [
            "",
            "000000000000",
            "ffffffffffff",
            "010203040506",
            "02abcd12345g",
        ] {
            assert!(local_target(mac, None).is_err());
        }
        for prefix in [0, 31, 32, 255] {
            let ip = Ipv4Addr::new(10, 0, 0, 1);
            assert!(local_target("020304050607", Some((ip, prefix))).is_err());
        }
    }

    #[test]
    fn broadcasts_on_seven_and_nine_once_per_address() {
        let addresses = |network| {
            destinations(&local_target("020304050607", network).unwrap())
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(addresses(None), ["255.255.255.255:7", "255.255.255.255:9"]);
        assert_eq!(
            addresses(Some((Ipv4Addr::new(10, 2, 4, 8), 23))),
            [
                "255.255.255.255:7",
                "255.255.255.255:9",
                "10.2.5.255:7",
                "10.2.5.255:9",
            ]
        );
    }
}
