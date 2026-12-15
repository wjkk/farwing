//! Windows DXVA11 and software video decode contract.

#![allow(unsafe_code)]

mod error;
#[cfg(windows)]
mod video;

pub use error::DecodeError;
#[cfg(windows)]
pub use video::{DecoderMode, DecoderNotification, VideoDecoderConfig};
