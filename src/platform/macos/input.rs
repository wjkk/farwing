//! macOS CoreGraphics (`CGEvent`) mouse, wheel, and USB-HID keyboard injector.
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

const K_CG_HID_EVENT_TAP: u32 = 0;

// CGEventType
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;

// CGMouseButton
const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
const K_CG_MOUSE_BUTTON_CENTER: u32 = 2;

// CGScrollEventUnit
const K_CG_SCROLL_EVENT_UNIT_PIXEL: u32 = 0;

// CGEventFlags
const K_CG_EVENT_FLAG_ALPHA_SHIFT: u64 = 0x0001_0000;
const K_CG_EVENT_FLAG_SHIFT: u64 = 0x0002_0000;
const K_CG_EVENT_FLAG_CONTROL: u64 = 0x0004_0000;
const K_CG_EVENT_FLAG_ALTERNATE: u64 = 0x0008_0000;
const K_CG_EVENT_FLAG_COMMAND: u64 = 0x0010_0000;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        mouse_type: u32,
        mouse_cursor_position: CGPoint,
        mouse_button: u32,
    ) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: bool,
    ) -> *mut c_void;
    fn CGEventCreateScrollWheelEvent(
        source: *const c_void,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        ...
    ) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CFRelease(cf: *const c_void);
}

/// Maps a USB HID Keyboard/Keypad usage (`(page << 16) | id`, page `0x07`) to
/// a macOS Carbon/CoreGraphics virtual keycode (`CGKeyCode`).
pub(crate) fn hid_to_cg_keycode(usage: u32) -> Option<u16> {
    if (usage >> 16) != 0x0007 {
        return None;
    }
    let id = (usage & 0xffff) as u16;
    let code = match id {
        // Letters A-Z
        0x04 => 0x00, // A
        0x05 => 0x0B, // B
        0x06 => 0x08, // C
        0x07 => 0x02, // D
        0x08 => 0x0E, // E
        0x09 => 0x03, // F
        0x0A => 0x05, // G
        0x0B => 0x04, // H
        0x0C => 0x22, // I
        0x0D => 0x26, // J
        0x0E => 0x28, // K
        0x0F => 0x25, // L
        0x10 => 0x2E, // M
        0x11 => 0x2D, // N
        0x12 => 0x1F, // O
        0x13 => 0x23, // P
        0x14 => 0x0C, // Q
        0x15 => 0x0F, // R
        0x16 => 0x01, // S
        0x17 => 0x11, // T
        0x18 => 0x20, // U
        0x19 => 0x09, // V
        0x1A => 0x0D, // W
        0x1B => 0x07, // X
        0x1C => 0x10, // Y
        0x1D => 0x06, // Z
        // Digits 1-0
        0x1E => 0x12, // 1
        0x1F => 0x13, // 2
        0x20 => 0x14, // 3
        0x21 => 0x15, // 4
        0x22 => 0x17, // 5
        0x23 => 0x16, // 6
        0x24 => 0x1A, // 7
        0x25 => 0x1C, // 8
        0x26 => 0x19, // 9
        0x27 => 0x1D, // 0
        // Controls & punctuation
        0x28 => 0x24, // Return
        0x29 => 0x35, // Escape
        0x2A => 0x33, // Backspace (Delete)
        0x2B => 0x30, // Tab
        0x2C => 0x31, // Space
        0x2D => 0x1B, // -
        0x2E => 0x18, // =
        0x2F => 0x21, // [
        0x30 => 0x1E, // ]
        0x31 => 0x2A, // \
        0x33 => 0x29, // ;
        0x34 => 0x27, // '
        0x35 => 0x32, // `
        0x36 => 0x2B, // ,
        0x37 => 0x2F, // .
        0x38 => 0x2C, // /
        0x39 => 0x39, // CapsLock
        // Function keys F1-F12
        0x3A => 0x7A, // F1
        0x3B => 0x78, // F2
        0x3C => 0x63, // F3
        0x3D => 0x76, // F4
        0x3E => 0x60, // F5
        0x3F => 0x61, // F6
        0x40 => 0x62, // F7
        0x41 => 0x64, // F8
        0x42 => 0x65, // F9
        0x43 => 0x6D, // F10
        0x44 => 0x67, // F11
        0x45 => 0x6F, // F12
        // Navigation
        0x4A => 0x73, // Home
        0x4B => 0x74, // PageUp
        0x4C => 0x75, // ForwardDelete
        0x4D => 0x77, // End
        0x4E => 0x79, // PageDown
        0x4F => 0x7C, // RightArrow
        0x50 => 0x7B, // LeftArrow
        0x51 => 0x7D, // DownArrow
        0x52 => 0x7E, // UpArrow
        // Keypad
        0x54 => 0x4B, // KP /
        0x55 => 0x43, // KP *
        0x56 => 0x4E, // KP -
        0x57 => 0x45, // KP +
        0x58 => 0x4C, // KP Enter
        0x59 => 0x53, // KP 1
        0x5A => 0x54, // KP 2
        0x5B => 0x55, // KP 3
        0x5C => 0x56, // KP 4
        0x5D => 0x57, // KP 5
        0x5E => 0x58, // KP 6
        0x5F => 0x59, // KP 7
        0x60 => 0x5B, // KP 8
        0x61 => 0x5C, // KP 9
        0x62 => 0x52, // KP 0
        0x63 => 0x41, // KP .
        // Modifiers
        0xE0 => 0x3B, // Left Control
        0xE1 => 0x38, // Left Shift
        0xE2 => 0x3A, // Left Alt/Option
        0xE3 => 0x37, // Left GUI/Command
        0xE4 => 0x3E, // Right Control
        0xE5 => 0x3C, // Right Shift
        0xE6 => 0x3D, // Right Alt/Option
        0xE7 => 0x36, // Right GUI/Command
        _ => return None,
    };
    Some(code)
}

fn modifier_bit(usage: u32) -> u64 {
    match usage {
        0x0007_0039 => K_CG_EVENT_FLAG_ALPHA_SHIFT,
        0x0007_00E0 | 0x0007_00E4 => K_CG_EVENT_FLAG_CONTROL,
        0x0007_00E1 | 0x0007_00E5 => K_CG_EVENT_FLAG_SHIFT,
        0x0007_00E2 | 0x0007_00E6 => K_CG_EVENT_FLAG_ALTERNATE,
        0x0007_00E3 | 0x0007_00E7 => K_CG_EVENT_FLAG_COMMAND,
        _ => 0,
    }
}

/// Map Farwing Input v2 wire button mask (`1`=Left, `2`=Right, `16`=Middle,
/// `32`=Back/X1, `64`=Forward/X2) to `(held_bit, down_event, up_event, cg_button)`.
pub(crate) fn wire_button_to_cg(button: u8) -> Option<(u8, u32, u32, u32)> {
    match button {
        1 => Some((
            1 << 0,
            K_CG_EVENT_LEFT_MOUSE_DOWN,
            K_CG_EVENT_LEFT_MOUSE_UP,
            K_CG_MOUSE_BUTTON_LEFT,
        )),
        2 => Some((
            1 << 1,
            K_CG_EVENT_RIGHT_MOUSE_DOWN,
            K_CG_EVENT_RIGHT_MOUSE_UP,
            K_CG_MOUSE_BUTTON_RIGHT,
        )),
        16 => Some((
            1 << 2,
            K_CG_EVENT_OTHER_MOUSE_DOWN,
            K_CG_EVENT_OTHER_MOUSE_UP,
            K_CG_MOUSE_BUTTON_CENTER,
        )),
        32 => Some((
            1 << 3,
            K_CG_EVENT_OTHER_MOUSE_DOWN,
            K_CG_EVENT_OTHER_MOUSE_UP,
            3,
        )),
        64 => Some((
            1 << 4,
            K_CG_EVENT_OTHER_MOUSE_DOWN,
            K_CG_EVENT_OTHER_MOUSE_UP,
            4,
        )),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct MacInputInjector {
    cursor_x: f64,
    cursor_y: f64,
    pressed_buttons: u8,
    modifier_flags: u64,
}

impl MacInputInjector {
    pub(crate) fn move_absolute(&mut self, x: f64, y: f64) {
        self.cursor_x = x;
        self.cursor_y = y;
        let (ev_type, btn) = if (self.pressed_buttons & (1 << 0)) != 0 {
            (K_CG_EVENT_LEFT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_LEFT)
        } else if (self.pressed_buttons & (1 << 1)) != 0 {
            (K_CG_EVENT_RIGHT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_RIGHT)
        } else if self.pressed_buttons != 0 {
            let other_btn = if (self.pressed_buttons & (1 << 2)) != 0 {
                K_CG_MOUSE_BUTTON_CENTER
            } else if (self.pressed_buttons & (1 << 3)) != 0 {
                3
            } else {
                4
            };
            (K_CG_EVENT_OTHER_MOUSE_DRAGGED, other_btn)
        } else {
            (K_CG_EVENT_MOUSE_MOVED, K_CG_MOUSE_BUTTON_LEFT)
        };
        self.post_mouse(ev_type, btn);
    }

    pub(crate) fn move_relative(&mut self, dx: i32, dy: i32) {
        self.move_absolute(self.cursor_x + f64::from(dx), self.cursor_y + f64::from(dy));
    }

    /// Inject a Farwing Input v2 mouse button edge (`1`=L, `2`=R, `16`=M, `32`=X1, `64`=X2).
    pub(crate) fn mouse_button(&mut self, button: u8, down: bool) {
        let Some((bit, down_ev, up_ev, cg_btn)) = wire_button_to_cg(button) else {
            return;
        };
        if down {
            self.pressed_buttons |= bit;
        } else {
            self.pressed_buttons &= !bit;
        }
        let ev_type = if down { down_ev } else { up_ev };
        self.post_mouse(ev_type, cg_btn);
    }

    /// Scroll wheel in 1/120 notch units (positive `dy` scrolls up).
    pub(crate) fn wheel(&mut self, dx_120: i32, dy_120: i32) {
        // Convert 1/120 notches into smooth pixel deltas (~36 px per notch).
        let py = (dy_120 * 36) / 120;
        let px = (dx_120 * 36) / 120;
        if px == 0 && py == 0 {
            return;
        }
        // SAFETY: CoreGraphics variadic scroll event with wheelCount=2.
        unsafe {
            let ev = CGEventCreateScrollWheelEvent(
                std::ptr::null(),
                K_CG_SCROLL_EVENT_UNIT_PIXEL,
                2,
                py,
                px,
            );
            if !ev.is_null() {
                CGEventSetFlags(ev, self.modifier_flags);
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev);
            }
        }
    }

    pub(crate) fn key(&mut self, usage: u32, down: bool) -> bool {
        let Some(keycode) = hid_to_cg_keycode(usage) else {
            return false;
        };
        let mod_bit = modifier_bit(usage);
        if mod_bit != 0 {
            if down {
                self.modifier_flags |= mod_bit;
            } else {
                self.modifier_flags &= !mod_bit;
            }
        }
        // SAFETY: posts a keyboard CGEvent and releases it immediately.
        unsafe {
            let ev = CGEventCreateKeyboardEvent(std::ptr::null(), keycode, down);
            if !ev.is_null() {
                CGEventSetFlags(ev, self.modifier_flags);
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev);
            }
        }
        true
    }

    fn post_mouse(&self, ev_type: u32, cg_btn: u32) {
        let pt = CGPoint {
            x: self.cursor_x,
            y: self.cursor_y,
        };
        // SAFETY: posts a mouse CGEvent and releases it immediately.
        unsafe {
            let ev = CGEventCreateMouseEvent(std::ptr::null(), ev_type, pt, cg_btn);
            if !ev.is_null() {
                CGEventSetFlags(ev, self.modifier_flags);
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_hid_usages_to_macos_keycodes() {
        assert_eq!(hid_to_cg_keycode(0x0007_0004), Some(0x00)); // A
        assert_eq!(hid_to_cg_keycode(0x0007_0028), Some(0x24)); // Return
        assert_eq!(hid_to_cg_keycode(0x0007_0029), Some(0x35)); // Escape
        assert_eq!(hid_to_cg_keycode(0x0007_002C), Some(0x31)); // Space
        assert_eq!(hid_to_cg_keycode(0x0007_00E3), Some(0x37)); // Left Command
        assert_eq!(hid_to_cg_keycode(0x0001_0001), None); // Wrong page
    }

    #[test]
    fn maps_all_input_v2_mouse_buttons_to_cg_mouse_events() {
        assert_eq!(
            wire_button_to_cg(1),
            Some((1 << 0, K_CG_EVENT_LEFT_MOUSE_DOWN, K_CG_EVENT_LEFT_MOUSE_UP, K_CG_MOUSE_BUTTON_LEFT))
        );
        assert_eq!(
            wire_button_to_cg(2),
            Some((1 << 1, K_CG_EVENT_RIGHT_MOUSE_DOWN, K_CG_EVENT_RIGHT_MOUSE_UP, K_CG_MOUSE_BUTTON_RIGHT))
        );
        assert_eq!(
            wire_button_to_cg(16),
            Some((1 << 2, K_CG_EVENT_OTHER_MOUSE_DOWN, K_CG_EVENT_OTHER_MOUSE_UP, K_CG_MOUSE_BUTTON_CENTER))
        );
        assert_eq!(
            wire_button_to_cg(32),
            Some((1 << 3, K_CG_EVENT_OTHER_MOUSE_DOWN, K_CG_EVENT_OTHER_MOUSE_UP, 3))
        );
        assert_eq!(
            wire_button_to_cg(64),
            Some((1 << 4, K_CG_EVENT_OTHER_MOUSE_DOWN, K_CG_EVENT_OTHER_MOUSE_UP, 4))
        );
        assert_eq!(wire_button_to_cg(0), None);
        assert_eq!(wire_button_to_cg(4), None);
    }
}
