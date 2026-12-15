//! macOS WoL module reusing pure-Rust magic packet construction (`wol/packet.rs`).
#[path = "wol/packet.rs"]
pub(crate) mod packet;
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
use packet::LanInfo;
use serde::{Deserialize, Serialize};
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

pub(crate) async fn wake_locally(_target: &farwing_protocol::api::WolTarget) -> Result<u32> {
    anyhow::bail!("local WoL relay is not configured on macOS yet")
}
