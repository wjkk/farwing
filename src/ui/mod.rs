//! GUI ownership and shared application controls.
pub(crate) mod branding;

#[cfg(all(windows, feature = "desktop"))]
mod app;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use app::{App, WindowConfig};
#[cfg(all(windows, feature = "controller"))]
pub(crate) mod chrome;
#[cfg(feature = "controller")]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) mod controls;
#[cfg(feature = "controller")]
pub(crate) mod fonts;
#[cfg(feature = "controller")]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) mod shortcuts;
#[cfg(feature = "controller")]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) mod theme;
#[cfg(all(windows, feature = "controller"))]
pub(crate) mod window_manager;
#[cfg(all(windows, feature = "controller"))]
use crate::platform::graphics as d3d11;

#[cfg(all(windows, feature = "desktop"))]
pub(crate) mod tray;
#[cfg(all(windows, feature = "desktop"))]
mod windows;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use crate::platform::voice_video::textures as video_textures;
#[cfg(all(windows, feature = "desktop"))]
use app::{AppFactory, AppSession};
#[cfg(all(windows, feature = "desktop"))]
use anyhow::Result;

#[cfg(all(windows, feature = "desktop"))]
pub(crate) fn run(config: WindowConfig, factory: AppFactory) -> Result<()> {
    windows::run(config, factory)
}
