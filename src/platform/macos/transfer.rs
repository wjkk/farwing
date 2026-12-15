//! macOS unified-memory frame delivery (zero-copy passthrough).
use super::capture::{Device, Frame};
use anyhow::Result;

pub(crate) struct Delivery {
    pub frame: Frame,
}

pub(crate) struct Transfer;

impl Transfer {
    pub fn new(_source: &Device, _destination: &Device, _frame: &Frame) -> Result<Self> {
        Ok(Self)
    }

    pub fn matches(&self, _source: &Device, _destination: &Device, _frame: &Frame) -> bool {
        true
    }

    pub fn copy(&mut self, frame: &Frame, _active: impl Fn() -> bool) -> Result<Option<Delivery>> {
        Ok(Some(Delivery {
            frame: frame.clone(),
        }))
    }
}
