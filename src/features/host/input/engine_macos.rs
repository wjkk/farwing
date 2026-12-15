//! macOS input execution engine backed by CoreGraphics (`CGEvent`) via `platform::macos::input`.
use super::wire::{Command, Event};
use crate::i18n::t;
use crate::platform::macos::input::{MacInputInjector, hid_to_cg_keycode};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub(super) const MIN_HOLD: Duration = Duration::from_millis(150);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Screen {
    pub id: i32,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl Screen {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.width > 0 && self.height > 0 && self.width <= 65536 && self.height <= 65536,
            "{}",
            t().features.input_screen_size_invalid
        );
        self.left
            .checked_add(self.width as i32)
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_screen_coordinates_overflow))?;
        self.top
            .checked_add(self.height as i32)
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_screen_coordinates_overflow))?;
        Ok(())
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Geometry {
    pub current: i32,
    pub screens: Vec<Screen>,
}

impl Geometry {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.screens.len() <= 32,
            "{}",
            t().features.input_screen_count_invalid
        );
        let mut ids = BTreeSet::new();
        for screen in &self.screens {
            screen.validate()?;
            ensure!(
                ids.insert(screen.id),
                "{}",
                t().features.input_screen_duplicate
            );
        }
        Ok(())
    }

    pub fn screen(&self, id: Option<i32>) -> Result<&Screen> {
        self.screens
            .iter()
            .find(|s| s.id == id.unwrap_or(self.current))
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_screen_gone))
    }
}

pub(super) struct Engine {
    injector: MacInputInjector,
    held_keys: BTreeMap<u32, Instant>,
    held_buttons: BTreeSet<u8>,
    hold: Duration,
    last_activity: Instant,
}

impl Engine {
    pub fn new(_service: bool, _pid: u32, _require_hid: bool) -> Result<Self> {
        Ok(Self {
            injector: MacInputInjector::default(),
            held_keys: BTreeMap::new(),
            held_buttons: BTreeSet::new(),
            hold: MIN_HOLD,
            last_activity: Instant::now(),
        })
    }

    pub fn backend(&self) -> &str {
        "macos-cgevent"
    }

    pub fn hold_timeout(&mut self, timeout: Duration) {
        self.hold = timeout.max(MIN_HOLD);
    }

    pub fn take_sas(&mut self) -> bool {
        false
    }

    pub fn apply(
        &mut self,
        event: Event,
        geometry: Geometry,
        permitted: impl Fn() -> bool,
    ) -> Result<()> {
        if !permitted() {
            return Ok(());
        }
        let now = Instant::now();
        self.last_activity = now;
        match event {
            Event::Heartbeat => {
                for seen in self.held_keys.values_mut() {
                    *seen = now;
                }
            }
            Event::Absolute { screen, x, y } => {
                let s = geometry.screen(screen)?;
                let cg_screens = crate::platform::macos::display::active_screens().ok();
                let (pt_w, pt_h, pt_left, pt_top) = cg_screens
                    .as_ref()
                    .and_then(|list| list.iter().find(|cs| cs.id == s.id))
                    .map(|cs| {
                        let scale = f64::from(cs.dpi_scale.unwrap_or(100)) / 100.0;
                        (
                            f64::from(cs.width) / scale.max(0.5),
                            f64::from(cs.height) / scale.max(0.5),
                            f64::from(cs.left),
                            f64::from(cs.top),
                        )
                    })
                    .unwrap_or((
                        f64::from(s.width),
                        f64::from(s.height),
                        f64::from(s.left),
                        f64::from(s.top),
                    ));
                let px = pt_left + x.clamp(0.0, 1.0) * (pt_w - 1.0).max(0.0);
                let py = pt_top + y.clamp(0.0, 1.0) * (pt_h - 1.0).max(0.0);
                self.injector.move_absolute(px, py);
            }
            Event::Relative { x, y } => {
                self.injector.move_relative(x, y);
            }
            Event::Button { button, down } => {
                if down {
                    self.held_buttons.insert(button);
                } else {
                    self.held_buttons.remove(&button);
                }
                self.injector.mouse_button(button, down);
            }
            Event::Wheel { x, y } => {
                self.injector.wheel(x, y);
            }
            Event::Key {
                usage,
                down,
                repeat: _,
            } => {
                if hid_to_cg_keycode(usage).is_some() {
                    if down {
                        self.held_keys.insert(usage, now);
                    } else {
                        self.held_keys.remove(&usage);
                    }
                    let _ = self.injector.key(usage, down);
                }
            }
            Event::Command(Command::Lock) => {
                let _ = std::process::Command::new("pmset")
                    .arg("displaysleepnow")
                    .status();
            }
            Event::Command(_)
            | Event::LockState { .. }
            | Event::Touch { .. }
            | Event::Pen { .. }
            | Event::PointerCancel => {}
        }
        Ok(())
    }

    pub fn release(&mut self) -> Result<()> {
        let keys: Vec<u32> = std::mem::take(&mut self.held_keys).into_keys().collect();
        for usage in keys {
            let _ = self.injector.key(usage, false);
        }
        let buttons: Vec<u8> = std::mem::take(&mut self.held_buttons).into_iter().collect();
        for button in buttons {
            self.injector.mouse_button(button, false);
        }
        Ok(())
    }

    pub fn synchronize(&mut self, _geometry: Geometry) -> Result<()> {
        Ok(())
    }

    pub fn tick(&mut self) -> Result<()> {
        if !self.held_keys.is_empty() && self.last_activity.elapsed() >= self.hold {
            let keys: Vec<u32> = std::mem::take(&mut self.held_keys).into_keys().collect();
            for usage in keys {
                let _ = self.injector.key(usage, false);
            }
        }
        Ok(())
    }
}
