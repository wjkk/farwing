//! macOS native OS services, media capture/encode, input, clipboard, and hardware probes.
#[cfg(feature = "publish")]
pub(crate) mod camera;
pub(crate) mod capture;
pub(crate) mod clipboard;
pub(crate) mod console;
pub(crate) mod credentials;
#[cfg(feature = "controller")]
pub(crate) mod decoder;
pub(crate) mod device_profile;
pub(crate) mod display;
pub(crate) mod display_hdr;
#[cfg(feature = "publish")]
pub(crate) mod encoder;
#[cfg(feature = "desktop")]
pub(crate) mod gui;
#[cfg(feature = "host")]
pub(crate) mod input;
#[cfg(feature = "controller")]
pub(crate) mod keymap;
pub(crate) mod lock;
pub(crate) mod loopback;
#[cfg(feature = "controller")]
pub(crate) mod metal_view;
pub(crate) mod network_watch;
pub(crate) mod route;
#[cfg(feature = "host")]
pub(crate) mod service;
#[cfg(feature = "publish")]
pub(crate) mod source;
pub(crate) mod tcc;
#[cfg(feature = "host")]
pub(crate) mod transfer;
#[cfg(feature = "desktop")]
mod tray;
#[cfg(feature = "controller")]
pub(crate) mod unlock;
pub(crate) mod vault;
#[cfg(feature = "controller")]
pub(crate) mod viewer;

pub(crate) mod webview_bridge;
#[cfg(feature = "controller")]
mod viewer_annotation;

#[cfg(feature = "controller")]
use winit::dpi::LogicalSize;

#[cfg(feature = "controller")]
const CONTROL_CENTER_MIN: LogicalSize<f64> = LogicalSize::new(820., 540.);

#[cfg(feature = "controller")]
fn tr<'a>(zh: &'a str, en: &'a str) -> &'a str {
    match crate::i18n::language() {
        crate::i18n::Language::ZhCn => zh,
        crate::i18n::Language::En => en,
    }
}
