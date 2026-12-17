//! Retire uncertain input before restoring a temporarily stalled activation.
use super::*;

pub(super) struct RecoveryState {
    mode: MouseMode,
    pub(super) confirmed: bool,
    dispatched: bool,
}

pub(crate) struct InputRecovery {
    pub epoch: u64,
    pub releases: Vec<InputEvent>,
    pub snapshot: HeldSnapshot,
}

pub(crate) enum InputWork {
    Event(QueuedInputEvent),
    Recovery(InputRecovery),
}

impl RemoteInput {
    // Input delivery is paused, but cursor/microphone/clipboard policy still
    // belongs to the user's active control intent until it is explicitly revoked.
    pub(crate) fn policy_mode(&self) -> MouseMode {
        let s = self.lock();
        s.transport_recovery.as_ref().map_or(s.mode, |r| r.mode)
    }

    pub(crate) fn transport_recovering(&self) -> bool {
        self.lock().transport_recovery.is_some()
    }

    pub(crate) fn recovered_mode(&self) -> Option<MouseMode> {
        self.lock()
            .transport_recovery
            .as_ref()
            .filter(|r| r.confirmed)
            .map(|r| r.mode)
    }

    pub(crate) fn recovery_current(&self, epoch: u64) -> bool {
        let s = self.lock();
        s.ready && !s.stopping && s.epoch == epoch && s.transport_recovery.is_some()
    }

    /// Drop a timed-out stateless motion/wheel/heartbeat sample without
    /// suspending control when neither side currently holds any key or button.
    pub(crate) fn drop_transient_timeout(&self, event: &QueuedInputEvent) -> bool {
        let transient = matches!(
            event.event,
            InputEvent::Absolute { .. }
                | InputEvent::Relative { .. }
                | InputEvent::Correction { .. }
                | InputEvent::Wheel { .. }
                | InputEvent::Heartbeat(_)
        );
        if !transient {
            return false;
        }
        let mut s = self.lock();
        if !s.ready
            || s.stopping
            || s.epoch != event.epoch
            || s.mode == MouseMode::View
            || !s.remote_keys.is_empty()
            || s.remote_held.iter().any(|&held| held)
            || !s.keys.is_empty()
            || s.held.iter().any(|&held| held)
        {
            return false;
        }
        s.in_flight = false;
        s.in_flight_motion = false;
        s.in_flight_assist = None;
        drop(s);
        self.drained.notify_waiters();
        true
    }

    pub(crate) fn pause_transport(&self, event: &QueuedInputEvent) -> Option<InputRecovery> {
        let mut s = self.lock();
        if !s.ready
            || s.stopping
            || s.epoch != event.epoch
            || s.mode == MouseMode::View
            || !Self::pending_current(&s, &event.event)
        {
            return None;
        }
        Self::begin_recovery_locked(&mut s);
        let recovery = Self::take_recovery_locked(&mut s);
        drop(s);
        self.drained.notify_waiters();
        self.repaint();
        recovery
    }

    // Producers retire uncertain input immediately. The sole transport sender
    // takes the release pass before dequeuing any new input, even with no keys
    // held and an otherwise empty queue.
    pub(crate) fn pause_for_recovery(&self, reason: &str) {
        let mut s = self.lock();
        if !Self::begin_recovery_locked(&mut s) {
            return;
        }
        tracing::warn!(reason, "remote input paused; automatic recovery pending");
        drop(s);
        self.wake.notify_one();
        self.drained.notify_waiters();
        self.repaint();
    }

    pub(super) fn begin_recovery_locked(s: &mut State) -> bool {
        if !s.ready || s.stopping || s.mode == MouseMode::View {
            return false;
        }
        let mode = s.mode;
        let owner = s.owner;
        // Retire uncertain remote holds and clear stale queued motion/presses,
        // while keeping `s.mode` and `s.owner` active so transient congestion
        // NEVER kicks the user back to View-only mode or cancels the in-flight
        // resync when the same focused window immediately sends new clicks.
        Self::release_locked(s);
        s.owner = owner;
        s.waiting_for_neutral = false;
        s.error = None;
        s.needs_reconcile_heartbeat = true;
        s.transport_recovery = Some(RecoveryState {
            mode,
            confirmed: false,
            dispatched: false,
        });
        true
    }

    pub(super) fn take_recovery_locked(s: &mut State) -> Option<InputRecovery> {
        let pending = s.transport_recovery.as_mut()?;
        if pending.dispatched || !s.ready || s.stopping {
            return None;
        }
        pending.dispatched = true;
        // Only release obligations + authoritative held snapshot survive.
        Some(InputRecovery {
            epoch: s.epoch,
            releases: s.queue.drain(..).collect(),
            snapshot: Self::held_snapshot(s),
        })
    }

    pub(crate) fn finish_transport_recovery(&self, epoch: u64, result: Result<()>) {
        let mut s = self.lock();
        if s.epoch != epoch || s.transport_recovery.is_none() {
            return;
        }
        s.transport_recovery = None;
        match result {
            Ok(()) => {
                // Releases + authoritative snapshot were queued on the reliable
                // ordered input lane strictly ahead of all subsequent input.
                s.remote_keys.clear();
                s.remote_held = [false; 5];
                s.needs_reconcile_heartbeat = false;
                tracing::info!(
                    "remote input state resynced without leaving control mode"
                );
            }
            Err(error) => {
                // Never drop control to View-only on transient transport failure;
                // actual disconnects are handled by `set_ready(false)`.
                s.needs_reconcile_heartbeat = true;
                tracing::warn!(%error, "remote input state resync send failed; will retry via heartbeat");
            }
        }
        drop(s);
        self.wake.notify_one();
        self.repaint();
    }
}
