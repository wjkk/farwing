//! Farwing Client: self-hosted remote desktop and streaming.

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("Farwing currently supports Windows and macOS only");

pub mod product;

pub const APP_NAME: &str = product::PRODUCT_NAME;
pub(crate) const VIEWER_TITLE_PREFIX: &str = "Farwing — ";
// `concat!` cannot read constants; keep the viewer title prefix in sync here.
const _: () = assert!(starts_with(VIEWER_TITLE_PREFIX, APP_NAME));
const fn starts_with(text: &str, prefix: &str) -> bool {
    let (text, prefix) = (text.as_bytes(), prefix.as_bytes());
    if text.len() < prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < prefix.len() {
        if text[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(windows)]
pub mod account;
#[cfg(windows)]
pub mod application;
pub mod diagnostics;
#[cfg(windows)]
pub mod features;
pub mod i18n;
pub mod media;
#[cfg(windows)]
pub mod protocol;
#[cfg(windows)]
pub mod session;
pub(crate) mod storage;
#[cfg(windows)]
pub mod transport;

#[cfg(windows)]
pub mod plugins;
#[cfg(windows)]
mod ui;

pub(crate) mod platform;

#[cfg(target_os = "macos")]
pub mod macos_probe {
    //! Diagnostic summary of the native macOS platform layer (Phase 0).
    use anyhow::Result;

    pub fn print_summary() -> Result<()> {
        let hw = crate::platform::macos::device_profile::Hardware::read()?;
        let ips = crate::platform::macos::device_profile::lan_ipv4_addresses();
        let route = crate::platform::macos::route::fingerprint();
        let data_dir = crate::product::local_data_dir()?;
        let mut rx = crate::media::audio::neteq::Receiver::new()?;
        let mut pcm = [0.0f32; 480 * 2];
        let mut stats = crate::media::audio::neteq::Statistics::default();
        rx.block(&mut pcm, &mut stats)?;
        println!("Farwing {} ({})", env!("CARGO_PKG_VERSION"), crate::product::current_platform().as_str());
        println!("  host      : {}", hw.name);
        println!("  os        : {}", hw.os);
        println!("  model     : {}", hw.base_board);
        println!("  cpu       : {}", hw.cpu);
        println!("  memory    : {} MiB", hw.memory);
        println!("  screen    : {}", hw.screen);
        println!("  mac       : {}", hw.mac);
        println!("  lan_ipv4  : {:?}", ips);
        println!("  route     : {:?}", route);
        println!("  data_dir  : {}", data_dir.display());
        println!("  neteq_ok  : output_samples={}", stats.output_samples);
        Ok(())
    }
}
