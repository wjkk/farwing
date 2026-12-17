//! macOS controller-side Windows lock-screen unlock helper.
//!
//! Stores per-host unlock credentials in the owner-only (`0o700`/`0o600`) local
//! macOS vault (`farwing.unlock:*`), validates US-ASCII HID typing support, and
//! executes a cancellable, single-shot unlock sequence (`Ctrl+Alt+Del` SAS ->
//! wait for LogonUI -> clear CapsLock -> HID keystrokes -> Enter).
use super::vault;
use crate::features::remote_input::SystemCommand;
use crate::features::stream_control::StreamControlHandle;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SERVICE: &str = "farwing.unlock";
const K: u32 = 0x0007_0000;
const HID_KEY_A: u32 = K | 0x04;
const HID_ENTER: u32 = K | 0x28;
const HID_BACKSPACE: u32 = K | 0x2A;
const HID_SPACE: u32 = K | 0x2C;
const HID_LEFT_CTRL: u32 = K | 0xE0;
const HID_LEFT_SHIFT: u32 = K | 0xE1;
const MAX_PASSWORD_LEN: usize = 256;

#[derive(Clone, Copy, Debug)]
pub(crate) struct UnlockTimings {
    pub turn_wait_timeout: Duration,
    pub post_sas_delay: Duration,
    pub lock_sync_delay: Duration,
    pub key_hold: Duration,
    pub key_gap: Duration,
    pub shift_gap: Duration,
    pub pre_enter_delay: Duration,
}

impl Default for UnlockTimings {
    fn default() -> Self {
        Self {
            turn_wait_timeout: Duration::from_secs(3),
            post_sas_delay: Duration::from_millis(1200),
            lock_sync_delay: Duration::from_millis(60),
            key_hold: Duration::from_millis(18),
            key_gap: Duration::from_millis(15),
            shift_gap: Duration::from_millis(15),
            pre_enter_delay: Duration::from_millis(60),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UnlockCredential {
    pub password: String,
    pub auto_unlock: bool,
}

impl fmt::Debug for UnlockCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockCredential")
            .field("password", &"[REDACTED]")
            .field("auto_unlock", &self.auto_unlock)
            .finish()
    }
}

/// Normalize a direct address (e.g. `203.0.113.10` or `203.0.113.10:28890`) into
/// a stable vault lookup key.
pub(crate) fn direct_target_key(address: &str) -> Option<String> {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = crate::transport::direct::Target::parse(trimmed)
        .map(|t| t.to_string())
        .unwrap_or_else(|_| trimmed.to_ascii_lowercase());
    Some(format!("direct:{normalized}"))
}

pub(crate) fn server_target_key(device_query: &str) -> Option<String> {
    let trimmed = device_query.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("server:{}", trimmed.to_ascii_lowercase()))
}

pub(crate) fn device_key(device_id: &str) -> Option<String> {
    let trimmed = device_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("device:{}", trimmed.to_ascii_lowercase()))
}

pub(crate) fn validate_password(password: &str) -> Result<()> {
    ensure!(!password.is_empty(), "解锁密码不能为空");
    ensure!(
        password.len() <= MAX_PASSWORD_LEN,
        "解锁密码长度不能超过 {MAX_PASSWORD_LEN} 字符"
    );
    for ch in password.chars() {
        ensure!(
            ascii_to_hid(ch).is_some(),
            "自动解锁目前仅支持标准英文键盘可打印 ASCII 字符（字母、数字、常见符号与空格）"
        );
    }
    Ok(())
}

pub(crate) fn load(host_key: &str) -> Result<Option<UnlockCredential>> {
    let key = vault::key(SERVICE, host_key);
    let Some(bytes) = vault::read(&key)? else {
        return Ok(None);
    };
    let cred: UnlockCredential =
        serde_json::from_slice(&bytes).context("解析已保存的解锁配置失败")?;
    Ok(Some(cred))
}

pub(crate) fn load_for_host(
    host_device_id: Option<&str>,
    target_key: Option<&str>,
) -> Option<UnlockCredential> {
    if let Some(dk) = host_device_id.and_then(device_key)
        && let Ok(Some(cred)) = load(&dk)
    {
        return Some(cred);
    }
    if let Some(tk) = target_key
        && let Ok(Some(cred)) = load(tk)
    {
        return Some(cred);
    }
    None
}

pub(crate) fn save(host_key: &str, cred: &UnlockCredential) -> Result<()> {
    validate_password(&cred.password)?;
    let bytes = serde_json::to_vec(cred).context("序列化解锁配置失败")?;
    vault::write(&vault::key(SERVICE, host_key), Some(&bytes))
}

pub(crate) fn delete(host_key: &str) -> Result<()> {
    vault::write(&vault::key(SERVICE, host_key), None)
}

/// Map a printable US-ASCII character (`0x20..=0x7E`) to `(usb_hid_usage, shift_needed)`
/// using Farwing Input v2's `(0x07 << 16) | id` encoding.
pub(crate) fn ascii_to_hid(ch: char) -> Option<(u32, bool)> {
    if !ch.is_ascii() {
        return None;
    }
    let b = ch as u8;
    let (id, shift) = match b {
        b'a'..=b'z' => (0x04 + u32::from(b - b'a'), false),
        b'A'..=b'Z' => (0x04 + u32::from(b - b'A'), true),
        b'1'..=b'9' => (0x1E + u32::from(b - b'1'), false),
        b'0' => (0x27, false),
        b'!' => (0x1E, true),
        b'@' => (0x1F, true),
        b'#' => (0x20, true),
        b'$' => (0x21, true),
        b'%' => (0x22, true),
        b'^' => (0x23, true),
        b'&' => (0x24, true),
        b'*' => (0x25, true),
        b'(' => (0x26, true),
        b')' => (0x27, true),
        b' ' => (0x2C, false),
        b'-' => (0x2D, false),
        b'_' => (0x2D, true),
        b'=' => (0x2E, false),
        b'+' => (0x2E, true),
        b'[' => (0x2F, false),
        b'{' => (0x2F, true),
        b']' => (0x30, false),
        b'}' => (0x30, true),
        b'\\' => (0x31, false),
        b'|' => (0x31, true),
        b';' => (0x33, false),
        b':' => (0x33, true),
        b'\'' => (0x34, false),
        b'"' => (0x34, true),
        b'`' => (0x35, false),
        b'~' => (0x35, true),
        b',' => (0x36, false),
        b'<' => (0x36, true),
        b'.' => (0x37, false),
        b'>' => (0x37, true),
        b'/' => (0x38, false),
        b'?' => (0x38, true),
        _ => return None,
    };
    Some((K | id, shift))
}

fn sleep_checked(
    total: Duration,
    cancel: &CancellationToken,
    sc: &StreamControlHandle,
    automatic: bool,
) -> bool {
    let slice = Duration::from_millis(50);
    let mut remaining = total;
    while !remaining.is_zero() {
        if cancel.is_cancelled() {
            return false;
        }
        if automatic && sc.host_locked() == Some(false) {
            return false;
        }
        let step = remaining.min(slice);
        std::thread::sleep(step);
        remaining = remaining.saturating_sub(step);
    }
    !cancel.is_cancelled() && !(automatic && sc.host_locked() == Some(false))
}

/// Wait until any in-flight `ControlTurn(take=true)` request settles on the host,
/// so `Ctrl+Alt+Del` (SAS) and unlock keystrokes on the fast FCT `CONTROL` channel
/// never race ahead of the `SESSION` channel control-token grant and get dropped.
pub(crate) fn wait_control_turn_ready(
    sc: &StreamControlHandle,
    cancel: &CancellationToken,
    automatic: bool,
    timeout: Duration,
) -> Result<bool> {
    let started = std::time::Instant::now();
    while sc.control_turn_pending() {
        if cancel.is_cancelled() || (automatic && sc.host_locked() == Some(false)) {
            return Ok(false);
        }
        if started.elapsed() >= timeout {
            bail!("等待远端确认键鼠控制权超时，请稍后重试");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if cancel.is_cancelled() || (automatic && sc.host_locked() == Some(false)) {
        return Ok(false);
    }
    if sc.mouse().mode() == crate::features::remote_input::MouseMode::View {
        bail!("远端未授予键鼠控制权，操作已取消");
    }
    if sc.mouse().waiting_for_neutral() {
        sc.mouse().confirm_neutral(sc.mouse().activation_generation());
    }
    Ok(true)
}

/// Run the Windows lock-screen unlock sequence on a helper thread.
///
/// When `automatic` is true, refuses to type unless the host explicitly reports
/// `host_locked() == Some(true)` and aborts immediately if the host unlocks
/// before typing completes.
pub(crate) fn run_unlock_sequence(
    sc: StreamControlHandle,
    owner: u64,
    password: String,
    cancel: CancellationToken,
    automatic: bool,
) -> Result<()> {
    run_unlock_sequence_with_timings(
        sc,
        owner,
        password,
        cancel,
        automatic,
        UnlockTimings::default(),
    )
}

pub(crate) fn run_unlock_sequence_with_timings(
    sc: StreamControlHandle,
    owner: u64,
    password: String,
    cancel: CancellationToken,
    automatic: bool,
    timings: UnlockTimings,
) -> Result<()> {
    validate_password(&password)?;
    if !sc.mouse().supports_system_commands() {
        bail!("当前被控端不是 Windows，无法执行 Windows 解锁");
    }
    if automatic && sc.host_locked() != Some(true) {
        bail!("远端当前未处于锁屏状态，已跳过自动解锁");
    }

    // Step 0: Wait for host ControlTurn confirmation before transmitting SAS/keys.
    if !wait_control_turn_ready(&sc, &cancel, automatic, timings.turn_wait_timeout)? {
        return Ok(());
    }

    // Step 1: Dismiss lock curtain / invoke Ctrl+Alt+Del (SAS) on Windows Server.
    if sc.peer_supports(crate::protocol::peer::feature::INPUT_SAS) {
        sc.mouse().system_command(owner, SystemCommand::Sas)?;
    } else {
        // Non-service host without SAS: tap Space to dismiss non-CAD lock curtain.
        sc.mouse().key(owner, HID_SPACE, true);
        std::thread::sleep(timings.key_hold);
        sc.mouse().key(owner, HID_SPACE, false);
    }

    // Step 2: Wait for Windows LogonUI password field to appear & take focus.
    if !sleep_checked(timings.post_sas_delay, &cancel, &sc, automatic) {
        return Ok(());
    }

    // Step 3: Ensure CapsLock is off and clear any stale partial password text.
    sc.mouse().sync_locks(owner, [false, false, false]);
    if !sleep_checked(timings.lock_sync_delay, &cancel, &sc, automatic) {
        return Ok(());
    }
    // Select-all + Backspace safely clears any stale characters in the password box.
    if sc.mouse().key(owner, HID_LEFT_CTRL, true) {
        std::thread::sleep(timings.shift_gap);
        sc.mouse().key(owner, HID_KEY_A, true);
        std::thread::sleep(timings.key_hold);
        sc.mouse().key(owner, HID_KEY_A, false);
        std::thread::sleep(timings.shift_gap);
        sc.mouse().key(owner, HID_LEFT_CTRL, false);
        std::thread::sleep(timings.key_gap);
        sc.mouse().key(owner, HID_BACKSPACE, true);
        std::thread::sleep(timings.key_hold);
        sc.mouse().key(owner, HID_BACKSPACE, false);
        std::thread::sleep(timings.key_gap);
    }

    // Step 4: Type password via physical USB HID keycodes.
    let mut shift_held = false;
    for ch in password.chars() {
        if cancel.is_cancelled() || (automatic && sc.host_locked() == Some(false)) {
            if shift_held {
                sc.mouse().key(owner, HID_LEFT_SHIFT, false);
            }
            return Ok(());
        }
        let Some((usage, need_shift)) = ascii_to_hid(ch) else {
            continue;
        };
        if need_shift != shift_held {
            sc.mouse().key(owner, HID_LEFT_SHIFT, need_shift);
            shift_held = need_shift;
            std::thread::sleep(timings.shift_gap);
        }
        if !sc.mouse().key(owner, usage, true) {
            if shift_held {
                sc.mouse().key(owner, HID_LEFT_SHIFT, false);
            }
            bail!("远端键盘输入暂不可用，解锁已中止");
        }
        std::thread::sleep(timings.key_hold);
        sc.mouse().key(owner, usage, false);
        std::thread::sleep(timings.key_gap);
    }
    if shift_held {
        sc.mouse().key(owner, HID_LEFT_SHIFT, false);
        std::thread::sleep(timings.shift_gap);
    }

    // Step 5: Submit password with Enter.
    if !sleep_checked(timings.pre_enter_delay, &cancel, &sc, automatic) {
        return Ok(());
    }
    sc.mouse().key(owner, HID_ENTER, true);
    std::thread::sleep(timings.key_hold);
    sc.mouse().key(owner, HID_ENTER, false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_printable_ascii_chars_map_to_valid_hid_usages() {
        let input = crate::features::remote_input::RemoteInput::default();
        input.set_keyboard_platform(farwing_protocol::Platform::Windows);
        input.set_ready(true);
        input
            .enable(crate::features::remote_input::MouseMode::Smart, false)
            .expect("enable Smart mouse mode");
        input.confirm_neutral(input.activation_generation());

        for b in 0x20u8..=0x7Eu8 {
            let ch = b as char;
            let mapped = ascii_to_hid(ch);
            assert!(mapped.is_some(), "missing HID mapping for ASCII {:?}", ch);
            let (usage, _) = mapped.unwrap();
            assert!(
                ((K | 0x04)..=(K | 0x38)).contains(&usage),
                "unexpected HID usage {usage:#x} for {:?}",
                ch
            );
            assert!(
                input.key(1, usage, true) && input.key(1, usage, false),
                "RemoteInput rejected HID usage {usage:#x} for {:?}",
                ch
            );
        }
        assert!(input.key(1, HID_LEFT_SHIFT, true) && input.key(1, HID_LEFT_SHIFT, false));
        assert!(input.key(1, HID_ENTER, true) && input.key(1, HID_ENTER, false));
        assert!(input.key(1, HID_SPACE, true) && input.key(1, HID_SPACE, false));
        assert_eq!(ascii_to_hid('a'), Some((K | 0x04, false)));
        assert_eq!(ascii_to_hid('A'), Some((K | 0x04, true)));
        assert_eq!(ascii_to_hid('1'), Some((K | 0x1E, false)));
        assert_eq!(ascii_to_hid('!'), Some((K | 0x1E, true)));
        assert_eq!(ascii_to_hid('0'), Some((K | 0x27, false)));
        assert_eq!(ascii_to_hid(')'), Some((K | 0x27, true)));
        assert_eq!(ascii_to_hid(' '), Some((HID_SPACE, false)));
        assert_eq!(ascii_to_hid('中'), None);
        assert_eq!(ascii_to_hid('\n'), None);
    }

    #[test]
    fn password_validation_and_debug_redaction() {
        assert!(validate_password("P@ssw0rd!2026").is_ok());
        assert!(validate_password("").is_err());
        assert!(validate_password("密码123").is_err());
        let cred = UnlockCredential {
            password: "SuperSecretPassword!".to_owned(),
            auto_unlock: true,
        };
        let dbg = format!("{cred:?}");
        assert!(!dbg.contains("SuperSecretPassword"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn direct_target_key_normalizes_default_port() {
        assert_eq!(
            direct_target_key("203.0.113.10"),
            Some("direct:203.0.113.10:28890".to_owned())
        );
        assert_eq!(
            direct_target_key("203.0.113.10:28890"),
            Some("direct:203.0.113.10:28890".to_owned())
        );
    }

    fn fast_timings() -> UnlockTimings {
        UnlockTimings {
            turn_wait_timeout: Duration::from_secs(2),
            post_sas_delay: Duration::from_millis(5),
            lock_sync_delay: Duration::from_millis(2),
            key_hold: Duration::from_millis(1),
            key_gap: Duration::from_millis(1),
            shift_gap: Duration::from_millis(1),
            pre_enter_delay: Duration::from_millis(2),
        }
    }

    fn make_ready_windows_stream_control(
        with_sas: bool,
    ) -> (
        StreamControlHandle,
        tokio::sync::mpsc::UnboundedReceiver<crate::features::stream_control::OutgoingControlMessage>,
    ) {
        use crate::diagnostics::performance::PerformanceMonitor;
        use crate::features::stream_control::wire::{self, Display, Displays, SessionBody};
        use crate::media::{ConnectionMediaOptions, LocalDisplayInfo};
        use crate::protocol::peer::{self, FrameType, feature, flags};

        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .expect("resolve media profile");
        let (sc, outgoing, _echo_rx) =
            StreamControlHandle::new(
                profile,
                PerformanceMonitor::new("test"),
                crate::features::stream_control::ControlEndpoints::native(),
                crate::protocol::peer::hello(&[]),
            );
        sc.set_feature_policy(crate::account::feature_ability::FeaturePolicy::direct());
        sc.set_viewing_enabled(true);
        sc.mouse()
            .set_keyboard_platform(farwing_protocol::Platform::Windows);
        sc.set_data_channel_open(peer::channel::CONTROL, true);
        sc.set_data_channel_open(peer::channel::SESSION, true);
        sc.set_transport_connected(true);

        let mut features = std::collections::BTreeMap::new();
        features.insert(feature::CLIPBOARD.to_owned(), 1);
        if with_sas {
            features.insert(feature::INPUT_SAS.to_owned(), 1);
        }
        let hello = farwing_protocol::peer::Hello::new(env!("CARGO_PKG_VERSION"), features);
        let hello_frame = peer::framed(FrameType::Hello, flags::RESPONSE, 1, &hello);
        sc.handle_protocol_message(&hello_frame)
            .expect("apply host HELLO response");

        let displays_frame = wire::push(SessionBody::Displays(Displays {
            displays: vec![Display {
                id: 0,
                name: "DISPLAY1".to_owned(),
                primary: true,
                width: 1024,
                height: 768,
                refresh_hz: 60,
                track: 0,
                ..Default::default()
            }],
            active: 0,
            ..Default::default()
        }));
        sc.handle_protocol_message(&displays_frame)
            .expect("apply host Displays push");
        assert!(sc.snapshot().ready, "StreamControlHandle must be ready");
        (sc, outgoing)
    }

    fn settle_pending_control_turn(
        sc: &StreamControlHandle,
        outgoing: &mut tokio::sync::mpsc::UnboundedReceiver<
            crate::features::stream_control::OutgoingControlMessage,
        >,
    ) {
        use crate::features::stream_control::wire;
        use crate::protocol::peer::{self, FrameType};
        let mut settled = false;
        while let Ok(msg) = outgoing.try_recv() {
            if let Ok((hdr, _)) = peer::decode(&msg.payload)
                && hdr.frame_type() == Some(FrameType::Session)
                && hdr.request_id != 0
            {
                let ok_reply = wire::answer(hdr.request_id, Ok(()));
                sc.handle_protocol_message(&ok_reply)
                    .expect("settle ControlTurn response");
                settled = true;
            }
        }
        assert!(settled, "expected outgoing ControlTurn request");
        assert!(
            !sc.control_turn_pending(),
            "ControlTurn must be settled after host response"
        );
    }

    #[tokio::test]
    async fn full_unlock_sequence_waits_for_control_turn_and_emits_exact_wire_frames() {
        use crate::features::host::input::wire::{self as host_wire, Command, Event as HostEvent};
        use crate::features::remote_input::{InputWork, MouseMode};
        use crate::protocol::host_event;

        let (sc, mut outgoing) = make_ready_windows_stream_control(true);
        // Host announces lock screen via HOST_EVENT.
        let locked_frame = host_event::encode(host_event::kind::SESSION_LOCKED, "");
        sc.handle_protocol_message(&locked_frame)
            .expect("apply SESSION_LOCKED");
        assert_eq!(sc.host_locked(), Some(true));

        // Enabling control queues ControlTurn(take=true) asynchronously.
        sc.set_mouse_mode(MouseMode::Local)
            .expect("enable Local mouse mode");
        sc.mouse()
            .confirm_neutral(sc.mouse().activation_generation());
        assert!(
            sc.control_turn_pending(),
            "ControlTurn must be pending before host responds"
        );

        let cancel = CancellationToken::new();
        let sc_bg = sc.clone();
        let cancel_bg = cancel.clone();
        let handle = std::thread::spawn(move || {
            run_unlock_sequence_with_timings(
                sc_bg,
                1,
                "Aa1! ".to_owned(),
                cancel_bg,
                true,
                fast_timings(),
            )
        });

        // While ControlTurn is still pending, unlock MUST NOT send SAS or keys early!
        tokio::time::sleep(Duration::from_millis(45)).await;
        let premature = tokio::time::timeout(Duration::from_millis(20), sc.mouse().next()).await;
        assert!(
            premature.is_err(),
            "unlock must wait for ControlTurn settlement before sending SAS/keys"
        );

        // Now host grants ControlTurn -> unlock proceeds and emits exact wire frames.
        settle_pending_control_turn(&sc, &mut outgoing);

        let mut decoded_events = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_millis(200), sc.mouse().next()).await {
                Ok(InputWork::Event(ev)) => {
                    let wire_bytes = ev.event.encode();
                    sc.mouse().complete(&ev, Ok(()));
                    let msg = crate::protocol::input::decode(&wire_bytes)
                        .expect("decode INPUT frame")
                        .expect("must be INPUT frame");
                    if let Some(host_ev) = host_wire::input(msg).expect("validate host input") {
                        host_ev.validate().expect("host event must validate");
                        decoded_events.push(host_ev);
                    }
                }
                Ok(InputWork::Recovery(_)) => panic!("unexpected recovery"),
                Err(_) => break,
            }
        }
        handle
            .join()
            .expect("unlock thread join")
            .expect("unlock sequence must succeed");

        assert_eq!(
            decoded_events,
            vec![
                HostEvent::Command(Command::SecureAttention),
                HostEvent::LockState {
                    caps: false,
                    num: false,
                    scroll: false,
                    seq: 0,
                },
                // Clear stale partial text: Ctrl+A + Backspace
                HostEvent::Key { usage: HID_LEFT_CTRL, down: true, repeat: false },
                HostEvent::Key { usage: HID_KEY_A, down: true, repeat: false },
                HostEvent::Key { usage: HID_KEY_A, down: false, repeat: false },
                HostEvent::Key { usage: HID_LEFT_CTRL, down: false, repeat: false },
                HostEvent::Key { usage: HID_BACKSPACE, down: true, repeat: false },
                HostEvent::Key { usage: HID_BACKSPACE, down: false, repeat: false },
                // 'A' (Shift down + A + Shift up for 'a')
                HostEvent::Key { usage: HID_LEFT_SHIFT, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x04, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x04, down: false, repeat: false },
                HostEvent::Key { usage: HID_LEFT_SHIFT, down: false, repeat: false },
                // 'a'
                HostEvent::Key { usage: K | 0x04, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x04, down: false, repeat: false },
                // '1'
                HostEvent::Key { usage: K | 0x1E, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x1E, down: false, repeat: false },
                // '!' (Shift down + 1 + Shift up for ' ')
                HostEvent::Key { usage: HID_LEFT_SHIFT, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x1E, down: true, repeat: false },
                HostEvent::Key { usage: K | 0x1E, down: false, repeat: false },
                HostEvent::Key { usage: HID_LEFT_SHIFT, down: false, repeat: false },
                // ' '
                HostEvent::Key { usage: HID_SPACE, down: true, repeat: false },
                HostEvent::Key { usage: HID_SPACE, down: false, repeat: false },
                // Enter
                HostEvent::Key { usage: HID_ENTER, down: true, repeat: false },
                HostEvent::Key { usage: HID_ENTER, down: false, repeat: false },
            ]
        );
    }

    #[test]
    fn automatic_unlock_refuses_when_host_unlocked_or_unknown() {
        use crate::features::remote_input::MouseMode;
        use crate::protocol::host_event;

        let (sc, mut outgoing) = make_ready_windows_stream_control(true);
        sc.set_mouse_mode(MouseMode::Local).unwrap();
        sc.mouse().confirm_neutral(sc.mouse().activation_generation());
        settle_pending_control_turn(&sc, &mut outgoing);

        // Unknown lock state (old host): automatic unlock MUST refuse.
        assert_eq!(sc.host_locked(), None);
        assert!(
            run_unlock_sequence_with_timings(
                sc.clone(),
                1,
                "Test123!".to_owned(),
                CancellationToken::new(),
                true,
                fast_timings(),
            )
            .is_err()
        );

        // Explicitly unlocked: automatic unlock MUST refuse.
        let unlocked = host_event::encode(host_event::kind::SESSION_UNLOCKED, "");
        sc.handle_protocol_message(&unlocked).unwrap();
        assert_eq!(sc.host_locked(), Some(false));
        assert!(
            run_unlock_sequence_with_timings(
                sc,
                1,
                "Test123!".to_owned(),
                CancellationToken::new(),
                true,
                fast_timings(),
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn manual_unlock_without_sas_falls_back_to_space_curtain_dismiss() {
        use crate::features::host::input::wire::{self as host_wire, Event as HostEvent};
        use crate::features::remote_input::{InputWork, MouseMode};

        let (sc, mut outgoing) = make_ready_windows_stream_control(false);
        sc.set_mouse_mode(MouseMode::Local).unwrap();
        sc.mouse().confirm_neutral(sc.mouse().activation_generation());
        settle_pending_control_turn(&sc, &mut outgoing);

        let sc_bg = sc.clone();
        let handle = std::thread::spawn(move || {
            run_unlock_sequence_with_timings(
                sc_bg,
                1,
                "x".to_owned(),
                CancellationToken::new(),
                false,
                fast_timings(),
            )
        });

        let mut events = Vec::new();
        while let Ok(InputWork::Event(ev)) =
            tokio::time::timeout(Duration::from_millis(120), sc.mouse().next()).await
        {
            let bytes = ev.event.encode();
            sc.mouse().complete(&ev, Ok(()));
            let msg = crate::protocol::input::decode(&bytes).unwrap().unwrap();
            if let Some(ev) = host_wire::input(msg).unwrap() {
                events.push(ev);
            }
        }
        handle.join().unwrap().unwrap();
        assert_eq!(
            events.first(),
            Some(&HostEvent::Key {
                usage: HID_SPACE,
                down: true,
                repeat: false
            })
        );
        assert_eq!(
            events.last(),
            Some(&HostEvent::Key {
                usage: HID_ENTER,
                down: false,
                repeat: false
            })
        );
    }
}
