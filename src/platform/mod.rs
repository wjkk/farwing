//! Native OS/driver implementations. Product policy belongs to sessions/features.
//! Select the real backend here; no placeholder implementations for future OSes.
pub(crate) mod activity;
pub(crate) mod cursor_shape;

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows::{
    camera, capture, decoder, display, display_hdr, encoder, graphics, loopback, source, surface,
    swapchain, transfer, video_shader,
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
pub(crate) use macos::{
    camera, capture, device_profile, display, display_hdr, encoder, loopback, network_watch,
    source, transfer, vault,
};
