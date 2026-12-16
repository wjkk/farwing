//! macOS `FrameSource` trait matching the host pipeline contract.
pub(crate) use super::capture::Device;
use super::capture::{Desktop, Frame, Source};
pub(crate) use crate::platform::activity::Work;
pub(crate) use crate::platform::cursor_shape::Snapshot;
use anyhow::Result;

pub(crate) fn device_lost(device: &Device) -> bool {
    device.is_removed()
}

pub(crate) trait FrameSource {
    fn device(&self) -> &Device;
    fn generation(&self) -> u64;
    fn available(&self) -> bool;
    fn hdr_available(&self) -> bool;
    fn backend_name(&self) -> &'static str;
    fn descriptor(&self) -> Source;
    fn cursor(&self) -> Option<Snapshot> {
        None
    }
    fn next(
        &mut self,
        timeout: u32,
        tier: crate::media::geometry::Tier,
        cursor: bool,
        hdr: bool,
        maximum: (u32, u32),
    ) -> Result<Option<Frame>>;
}

pub(crate) fn open(source: &Source) -> Result<Box<dyn FrameSource>> {
    match source {
        Source::Screen(screen) => Ok(Box::new(Desktop::open_selected(screen)?)),
        Source::Camera(spec) => Ok(Box::new(super::camera::Capture::open(spec)?)),
    }
}

impl FrameSource for Desktop {
    fn device(&self) -> &Device {
        &self.device
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn available(&self) -> bool {
        self.available
    }
    fn hdr_available(&self) -> bool {
        Desktop::hdr_available(self)
    }
    fn backend_name(&self) -> &'static str {
        Desktop::backend_name(self)
    }
    fn descriptor(&self) -> Source {
        Source::Screen(self.screen.clone())
    }
    fn next(
        &mut self,
        timeout: u32,
        tier: crate::media::geometry::Tier,
        cursor: bool,
        hdr: bool,
        maximum: (u32, u32),
    ) -> Result<Option<Frame>> {
        Desktop::next(self, timeout, tier, cursor, hdr, maximum)
    }
}
