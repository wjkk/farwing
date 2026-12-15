//! Native OS/driver implementations. Product policy belongs to sessions/features.
//! Select the real backend here; no placeholder implementations for future OSes.
pub(crate) mod activity;

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows::{
    camera, capture, decoder, display, display_hdr, encoder, graphics, source, surface, swapchain,
    transfer, video_shader,
};
#[cfg(windows)]
pub(crate) use windows::device_profile;
#[cfg(windows)]
pub(crate) use windows::host_service::vault;
#[cfg(windows)]
pub(crate) use windows::wol as network_watch;

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{device_profile, network_watch, vault};
