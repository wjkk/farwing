//! macOS camera facade (no virtual/remote camera streaming in Phase 1B).
use crate::media::camera::{Camera, Control, ControlState};
use anyhow::{Result, bail};

pub(crate) fn list() -> Result<Vec<Camera>> {
    Ok(Vec::new())
}

pub(crate) fn default_adapter() -> Result<u64> {
    Ok(1)
}

pub(crate) fn controls(_camera: &str) -> Result<Vec<ControlState>> {
    Ok(Vec::new())
}

pub(crate) fn set_control(_camera_id: &str, _control: Control, _value: i32, _auto: bool) -> Result<()> {
    bail!("camera controls are not supported on macOS yet")
}
