//! Map physical `winit::keyboard::KeyCode` values to USB HID usages `(0x07 << 16) | id`
//! matching Farwing Input v2 (`docs/protocol/v2-design.md` §7).
use winit::keyboard::KeyCode;

const K: u32 = 0x07 << 16;

pub(crate) fn map_macos_key_for_remote(
    code: KeyCode,
    host_is_windows: bool,
    swap_cmd_ctrl: bool,
) -> Option<u32> {
    let code = if host_is_windows && swap_cmd_ctrl {
        match code {
            KeyCode::SuperLeft => KeyCode::ControlLeft,
            KeyCode::ControlLeft => KeyCode::SuperLeft,
            KeyCode::SuperRight => KeyCode::ControlRight,
            KeyCode::ControlRight => KeyCode::SuperRight,
            other => other,
        }
    } else {
        code
    };
    winit_keycode_to_hid(code)
}

pub(crate) fn winit_keycode_to_hid(code: KeyCode) -> Option<u32> {
    Some(match code {
        KeyCode::KeyA => K | 0x04,
        KeyCode::KeyB => K | 0x05,
        KeyCode::KeyC => K | 0x06,
        KeyCode::KeyD => K | 0x07,
        KeyCode::KeyE => K | 0x08,
        KeyCode::KeyF => K | 0x09,
        KeyCode::KeyG => K | 0x0a,
        KeyCode::KeyH => K | 0x0b,
        KeyCode::KeyI => K | 0x0c,
        KeyCode::KeyJ => K | 0x0d,
        KeyCode::KeyK => K | 0x0e,
        KeyCode::KeyL => K | 0x0f,
        KeyCode::KeyM => K | 0x10,
        KeyCode::KeyN => K | 0x11,
        KeyCode::KeyO => K | 0x12,
        KeyCode::KeyP => K | 0x13,
        KeyCode::KeyQ => K | 0x14,
        KeyCode::KeyR => K | 0x15,
        KeyCode::KeyS => K | 0x16,
        KeyCode::KeyT => K | 0x17,
        KeyCode::KeyU => K | 0x18,
        KeyCode::KeyV => K | 0x19,
        KeyCode::KeyW => K | 0x1a,
        KeyCode::KeyX => K | 0x1b,
        KeyCode::KeyY => K | 0x1c,
        KeyCode::KeyZ => K | 0x1d,
        KeyCode::Digit1 => K | 0x1e,
        KeyCode::Digit2 => K | 0x1f,
        KeyCode::Digit3 => K | 0x20,
        KeyCode::Digit4 => K | 0x21,
        KeyCode::Digit5 => K | 0x22,
        KeyCode::Digit6 => K | 0x23,
        KeyCode::Digit7 => K | 0x24,
        KeyCode::Digit8 => K | 0x25,
        KeyCode::Digit9 => K | 0x26,
        KeyCode::Digit0 => K | 0x27,
        KeyCode::Enter => K | 0x28,
        KeyCode::Escape => K | 0x29,
        KeyCode::Backspace => K | 0x2a,
        KeyCode::Tab => K | 0x2b,
        KeyCode::Space => K | 0x2c,
        KeyCode::Minus => K | 0x2d,
        KeyCode::Equal => K | 0x2e,
        KeyCode::BracketLeft => K | 0x2f,
        KeyCode::BracketRight => K | 0x30,
        KeyCode::Backslash => K | 0x31,
        KeyCode::Semicolon => K | 0x33,
        KeyCode::Quote => K | 0x34,
        KeyCode::Backquote => K | 0x35,
        KeyCode::Comma => K | 0x36,
        KeyCode::Period => K | 0x37,
        KeyCode::Slash => K | 0x38,
        KeyCode::CapsLock => K | 0x39,
        KeyCode::F1 => K | 0x3a,
        KeyCode::F2 => K | 0x3b,
        KeyCode::F3 => K | 0x3c,
        KeyCode::F4 => K | 0x3d,
        KeyCode::F5 => K | 0x3e,
        KeyCode::F6 => K | 0x3f,
        KeyCode::F7 => K | 0x40,
        KeyCode::F8 => K | 0x41,
        KeyCode::F9 => K | 0x42,
        KeyCode::F10 => K | 0x43,
        KeyCode::F11 => K | 0x44,
        KeyCode::F12 => K | 0x45,
        KeyCode::PrintScreen => K | 0x46,
        KeyCode::ScrollLock => K | 0x47,
        KeyCode::Pause => K | 0x48,
        KeyCode::Insert => K | 0x49,
        KeyCode::Home => K | 0x4a,
        KeyCode::PageUp => K | 0x4b,
        KeyCode::Delete => K | 0x4c,
        KeyCode::End => K | 0x4d,
        KeyCode::PageDown => K | 0x4e,
        KeyCode::ArrowRight => K | 0x4f,
        KeyCode::ArrowLeft => K | 0x50,
        KeyCode::ArrowDown => K | 0x51,
        KeyCode::ArrowUp => K | 0x52,
        KeyCode::NumLock => K | 0x53,
        KeyCode::NumpadDivide => K | 0x54,
        KeyCode::NumpadMultiply => K | 0x55,
        KeyCode::NumpadSubtract => K | 0x56,
        KeyCode::NumpadAdd => K | 0x57,
        KeyCode::NumpadEnter => K | 0x58,
        KeyCode::Numpad1 => K | 0x59,
        KeyCode::Numpad2 => K | 0x5a,
        KeyCode::Numpad3 => K | 0x5b,
        KeyCode::Numpad4 => K | 0x5c,
        KeyCode::Numpad5 => K | 0x5d,
        KeyCode::Numpad6 => K | 0x5e,
        KeyCode::Numpad7 => K | 0x5f,
        KeyCode::Numpad8 => K | 0x60,
        KeyCode::Numpad9 => K | 0x61,
        KeyCode::Numpad0 => K | 0x62,
        KeyCode::NumpadDecimal => K | 0x63,
        KeyCode::ControlLeft => K | 0xe0,
        KeyCode::ShiftLeft => K | 0xe1,
        KeyCode::AltLeft => K | 0xe2,
        KeyCode::SuperLeft => K | 0xe3,
        KeyCode::ControlRight => K | 0xe4,
        KeyCode::ShiftRight => K | 0xe5,
        KeyCode::AltRight => K | 0xe6,
        KeyCode::SuperRight => K | 0xe7,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::host::input::wire::Event;

    #[test]
    fn command_and_control_swap_only_for_windows_when_enabled() {
        for (key, original, swapped) in [
            (KeyCode::SuperLeft, 0xe3, 0xe0),
            (KeyCode::ControlLeft, 0xe0, 0xe3),
            (KeyCode::SuperRight, 0xe7, 0xe4),
            (KeyCode::ControlRight, 0xe4, 0xe7),
            (KeyCode::ShiftRight, 0xe5, 0xe5),
            (KeyCode::KeyC, 0x06, 0x06),
            (KeyCode::Enter, 0x28, 0x28),
        ] {
            for (windows, swap, expected) in [
                (true, true, swapped),
                (true, false, original),
                (false, true, original),
                (false, false, original),
            ] {
                assert_eq!(
                    map_macos_key_for_remote(key, windows, swap),
                    Some(0x0007_0000 | expected),
                    "{key:?}, windows={windows}, swap={swap}"
                );
            }
        }
        assert_eq!(map_macos_key_for_remote(KeyCode::Fn, true, true), None);
    }

    #[test]
    fn mapped_winit_keycodes_are_valid_input_v2_hid_usages() {
        let samples = [
            KeyCode::KeyA,
            KeyCode::KeyZ,
            KeyCode::Digit0,
            KeyCode::Enter,
            KeyCode::Escape,
            KeyCode::Backspace,
            KeyCode::Tab,
            KeyCode::Space,
            KeyCode::F1,
            KeyCode::F12,
            KeyCode::ArrowUp,
            KeyCode::ArrowLeft,
            KeyCode::ControlLeft,
            KeyCode::ShiftLeft,
            KeyCode::AltLeft,
            KeyCode::SuperLeft,
        ];
        for key in samples {
            let usage = winit_keycode_to_hid(key).expect("keycode must map to HID usage");
            let event = Event::Key {
                usage,
                down: true,
                repeat: false,
            };
            event.validate().expect("HID usage must pass Input v2 validation");
        }
    }
}
