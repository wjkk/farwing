//! macOS active display enumeration via CoreGraphics.
use crate::media::capture::Screen;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::NonNull;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetRefreshRate(mode: *const c_void) -> f64;
    fn CGDisplayModeRetain(mode: *const c_void) -> *mut c_void;
    fn CGDisplayModeRelease(mode: *const c_void);
    fn CGDisplayIsBuiltin(display: u32) -> u32;
    fn CGDisplayVendorNumber(display: u32) -> u32;
    fn CGDisplayModelNumber(display: u32) -> u32;
    fn CGDisplaySerialNumber(display: u32) -> u32;
}

unsafe extern "C" {
    fn fw_macos_display_modes(
        display: u32,
        context: *mut c_void,
        visit: unsafe extern "C" fn(*mut c_void, *const c_void),
    );
    fn fw_macos_display_apply(display: u32, mode: *const c_void) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ModeInfo {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub scale: u32,
}

pub(crate) struct DisplayMode(NonNull<c_void>);
// Immutable CGDisplayModeRefs can be retained and released on different threads.
unsafe impl Send for DisplayMode {}

impl DisplayMode {
    unsafe fn retain(raw: *const c_void) -> Self {
        let retained = unsafe { CGDisplayModeRetain(raw) };
        Self(NonNull::new(retained).expect("retaining a valid display mode"))
    }

    pub(crate) fn retained(&self) -> Self {
        unsafe { Self::retain(self.0.as_ptr()) }
    }

    pub(crate) fn current(display: u32) -> Result<Self> {
        let raw = unsafe { CGDisplayCopyDisplayMode(display) };
        Ok(Self(
            NonNull::new(raw.cast_mut()).context("missing current display mode")?,
        ))
    }

    pub(crate) fn info(&self) -> ModeInfo {
        let mode = self.0.as_ptr();
        let width = unsafe { CGDisplayModeGetPixelWidth(mode) } as u32;
        let logical = unsafe { CGDisplayModeGetWidth(mode) } as u32;
        let hz = unsafe { CGDisplayModeGetRefreshRate(mode) };
        ModeInfo {
            width,
            height: unsafe { CGDisplayModeGetPixelHeight(mode) } as u32,
            hz: if hz.is_finite() && hz >= 1.0 {
                hz.round() as u32
            } else {
                60
            },
            scale: if logical > 0 && width > logical {
                200
            } else {
                100
            },
        }
    }

    pub(crate) fn apply(&self, display: u32) -> Result<()> {
        let status = unsafe { fw_macos_display_apply(display, self.0.as_ptr()) };
        ensure!(
            status == 0,
            "display {display} mode change failed (status={status})"
        );
        Ok(())
    }
}

impl Drop for DisplayMode {
    fn drop(&mut self) {
        unsafe { CGDisplayModeRelease(self.0.as_ptr()) };
    }
}

pub(crate) fn modes(display: u32) -> BTreeMap<ModeInfo, DisplayMode> {
    unsafe extern "C" fn visit(ctx: *mut c_void, raw: *const c_void) {
        // The array owns raw only during this synchronous visit.
        let modes = unsafe { &mut *ctx.cast::<BTreeMap<ModeInfo, DisplayMode>>() };
        let mode = unsafe { DisplayMode::retain(raw) };
        modes.entry(mode.info()).or_insert(mode);
    }
    let mut modes = BTreeMap::new();
    unsafe { fw_macos_display_modes(display, std::ptr::from_mut(&mut modes).cast(), visit) };
    modes
}

/// Enumerate all active macOS displays as Farwing [`Screen`] descriptors.
pub(crate) fn active_screens() -> Result<Vec<Screen>> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    // SAFETY: ids holds up to 32 display IDs and count receives the actual number.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    ensure!(err == 0, "CGGetActiveDisplayList failed (status={err})");
    let main_id = unsafe { CGMainDisplayID() };
    let mut screens = Vec::with_capacity(count as usize);

    for (idx, &cg_id) in ids[..count as usize].iter().enumerate() {
        // SAFETY: cg_id is an active CGDirectDisplayID returned above.
        let bounds = unsafe { CGDisplayBounds(cg_id) };
        let mode = DisplayMode::current(cg_id)
            .map(|mode| mode.info())
            .unwrap_or(ModeInfo {
                width: bounds.size.width.round().max(1.0) as u32,
                height: bounds.size.height.round().max(1.0) as u32,
                hz: 60,
                scale: 100,
            });
        let builtin = unsafe { CGDisplayIsBuiltin(cg_id) != 0 };
        let vendor = unsafe { CGDisplayVendorNumber(cg_id) };
        let model = unsafe { CGDisplayModelNumber(cg_id) };
        let display_name = if builtin {
            "Built-in Display".to_owned()
        } else {
            format!("Display {} ({vendor:04x}:{model:04x})", idx + 1)
        };

        screens.push(Screen {
            id: idx as i32,
            device_name: format!("cg:{cg_id}"),
            display_name,
            width: mode.width.max(1),
            height: mode.height.max(1),
            left: bounds.origin.x.round() as i32,
            top: bounds.origin.y.round() as i32,
            primary: cg_id == main_id,
            fps: mode.hz,
            dpi_scale: Some(mode.scale),
            hdr: super::display_hdr::is_hdr(cg_id),
            adapter: 1,
            render_adapter: None,
            identity: Some(identity(cg_id)),
        });
    }
    Ok(screens)
}

/// Extract the `CGDirectDisplayID` from a macOS [`Screen::device_name`] (`"cg:<id>"`).
pub(crate) fn cg_display_id(screen: &Screen) -> Option<u32> {
    screen.device_name.strip_prefix("cg:")?.parse().ok()
}

pub(crate) fn identity(id: u32) -> String {
    let vendor = unsafe { CGDisplayVendorNumber(id) };
    let model = unsafe { CGDisplayModelNumber(id) };
    let serial = unsafe { CGDisplaySerialNumber(id) };
    format!("cg:{id}:{vendor:04x}:{model:04x}:{serial:08x}")
}

pub fn detect_local_display() -> Result<crate::media::LocalDisplayInfo> {
    let screens = active_screens()?;
    let primary = screens
        .iter()
        .find(|s| s.primary)
        .or_else(|| screens.first())
        .ok_or_else(|| anyhow::anyhow!("no active macOS display detected"))?;
    let refresh_hz = screens.iter().map(|s| s.fps).max().unwrap_or(60).max(30);
    Ok(crate::media::LocalDisplayInfo {
        width: primary.width,
        height: primary.height,
        refresh_hz,
    })
}

pub(crate) mod topology {
    use super::active_screens;
    use anyhow::Result;
    use serde::{Deserialize, Serialize};
    use std::time::Duration;

    pub(crate) const INVENTORY_REUSE: Duration = Duration::from_secs(10);
    pub(crate) const INVENTORY_KEEP: Duration = Duration::from_secs(180);

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub(crate) struct Mode {
        pub width: u32,
        pub height: u32,
        pub hz: u32,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Dpi {
        pub current: u32,
        pub recommended: u32,
        pub supported: Vec<u32>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    #[allow(dead_code)]
    pub(crate) enum VirtualProvider {
        Foreign,
        Farwing,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Target {
        pub identity: String,
        pub name: String,
        pub source: String,
        pub adapter: u64,
        pub active: bool,
        pub available: bool,
        pub virtual_provider: Option<VirtualProvider>,
        pub modes: Vec<Mode>,
        pub preferred_mode: Option<(u32, u32)>,
        pub dpi: Option<Dpi>,
        pub hdr_supported: bool,
    }

    impl Target {
        pub(crate) fn foreign(&self) -> bool {
            self.virtual_provider == Some(VirtualProvider::Foreign)
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub(crate) struct SavedTopology {
        pub active_identities: Vec<String>,
    }

    pub(crate) struct Topology {
        screens: Vec<crate::media::capture::Screen>,
    }

    impl Topology {
        pub(crate) fn query(_active_only: bool) -> Result<Self> {
            Ok(Self {
                screens: active_screens()?,
            })
        }

        pub(crate) fn targets_within(&self, _max_age: Duration) -> Result<Vec<Target>> {
            Ok(self
                .screens
                .iter()
                .map(|s| {
                    let available = super::cg_display_id(s)
                        .map(super::modes)
                        .unwrap_or_default();
                    let mut sizes = vec![(s.width, s.height, s.fps)];
                    sizes.extend(available.keys().map(|m| (m.width, m.height, m.hz)));
                    sizes.sort_unstable();
                    sizes.dedup();
                    let mut supported: Vec<_> = available.keys().map(|m| m.scale).collect();
                    supported.extend(s.dpi_scale);
                    supported.sort_unstable();
                    supported.dedup();
                    let dpi = s.dpi_scale.map(|current| Dpi {
                        current,
                        recommended: current,
                        supported,
                    });
                    Target {
                        identity: s.identity.clone().unwrap_or_else(|| s.device_name.clone()),
                        name: s.display_name.clone(),
                        source: s.device_name.clone(),
                        adapter: s.adapter,
                        active: true,
                        available: true,
                        virtual_provider: None,
                        modes: sizes
                            .into_iter()
                            .map(|(width, height, hz)| Mode { width, height, hz })
                            .collect(),
                        preferred_mode: Some((s.width, s.height)),
                        dpi,
                        hdr_supported: s.hdr,
                    }
                })
                .collect())
        }

        pub(crate) fn snapshot(&self) -> Result<SavedTopology> {
            Ok(SavedTopology {
                active_identities: self
                    .screens
                    .iter()
                    .map(|s| s.identity.clone().unwrap_or_else(|| s.device_name.clone()))
                    .collect(),
            })
        }
    }

    pub(crate) fn set_virtual_hdr(_identity: &str, _enabled: bool) -> Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_active_macos_screens() {
        let screens = active_screens().expect("active_screens should succeed");
        assert!(!screens.is_empty(), "expected at least one display");
        assert!(screens.iter().any(|s| s.primary));
        for s in &screens {
            assert!(s.width > 0 && s.height > 0);
            assert!(cg_display_id(s).is_some());
        }
    }
}
