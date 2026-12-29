//! Native idle timer → `AppEvent::IdleExpired` (P1-D2c Task 3, spec §3.5).
//!
//! Windows has no per-window "idle" event, so this polls system-wide last-input time
//! (`GetLastInputInfo`) once a second and emits `IdleExpired` when idle time crosses
//! the operator's `idle_reset_seconds` threshold — UNCONDITIONALLY, with no FSM-state
//! check here: `kiosk_core::app::state::Machine` already no-ops `IdleExpired` outside
//! `Online` (P1-D1 rule 9), so re-checking state here would just be a second, drifting
//! copy of that gate.
//!
//! The one thing this module owns is the LATCH ([`should_fire`]): fire once when idle
//! crosses the threshold, then stay quiet until activity resumes (idle drops back below
//! threshold), so a kiosk left untouched for hours doesn't re-fire every second.
//! `threshold == 0` means the feature is off — never fires (spec: `idle_reset_seconds:
//! 0` disables idle reset).

use kiosk_core::app::state::Event as AppEvent;

/// Pure latch decision: fire iff idle timeout is enabled (`threshold != 0`), idle time
/// has reached/crossed it, and this episode hasn't already fired. The caller clears
/// `already_fired` once idle drops back below `threshold` (activity resumed), so the
/// next crossing fires again.
pub fn should_fire(idle_secs: u64, threshold: u64, already_fired: bool) -> bool {
    threshold != 0 && idle_secs >= threshold && !already_fired
}

/// `reset`: `content.idle_reset_seconds`. `screensaver`: `display.screensaver_seconds`, which has
/// no latch: the state machine ignores a screen saver that is already on, and needs the repeat
/// to start it again after a lost connection. Zero turns either off. `idle_secs`: how long nobody
/// has used the device.
pub async fn run(
    reset: u64,
    screensaver: u64,
    idle_secs: fn() -> u64,
    tx: tokio::sync::mpsc::Sender<AppEvent>,
    cancel: tokio_util::sync::CancellationToken,
) {
    let mut already_fired = false;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
        }
        let secs = idle_secs();
        if should_fire(secs, reset, already_fired) {
            let _ = tx.try_send(AppEvent::IdleExpired);
            already_fired = true;
        } else if secs < reset {
            already_fired = false;
        }
        if should_fire(secs, screensaver, false) {
            let _ = tx.try_send(AppEvent::ScreensaverDue);
        }
    }
}

/// When somebody last used the kiosk, on systems that do not know it themselves. `Instant`, so a
/// change to the date cannot fire or stall the reset.
static LAST_INPUT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn note_activity() {
    *LAST_INPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
}

/// For [`run`]: seconds since the last [`note_activity`].
pub fn idle_secs() -> u64 {
    LAST_INPUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map_or(0, |last| last.elapsed().as_secs())
}

#[cfg(test)]
mod tests {
    use super::{run, should_fire, AppEvent};

    #[tokio::test(start_paused = true)]
    async fn the_reset_fires_once_and_the_screensaver_repeats() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let cancel = tokio_util::sync::CancellationToken::new();
        tokio::spawn(run(200, 300, || 300, tx, cancel.clone()));

        let mut events = Vec::new();
        for _ in 0..3 {
            events.push(rx.recv().await.unwrap());
        }
        cancel.cancel();
        let due = AppEvent::ScreensaverDue;
        assert_eq!(events, [AppEvent::IdleExpired, due.clone(), due]);
    }

    #[test]
    fn fires_once_when_idle_exceeds_threshold() {
        assert!(should_fire(200, 180, false)); // crossed, not yet fired -> fire
        assert!(!should_fire(200, 180, true)); // already fired this episode -> no repeat
        assert!(!should_fire(10, 180, false)); // below threshold -> no
    }

    #[test]
    fn threshold_zero_never_fires() {
        assert!(!should_fire(9999, 0, false)); // 0 = off
    }
}
