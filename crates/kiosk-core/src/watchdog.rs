//! Restart rules for the launcher (spec §3.1). The app checks itself and ends with a code
//! that says why (`kiosk-main/src/selfwatch.rs`); the launcher waits for that, asks this
//! module what to log and how long to wait, and starts the app again.
//!
//! No process and no clock in here: the launcher passes the times in.

use crate::logging::event::Event as LogEvent;

/// Staff left the kiosk with the PIN: the launcher ends too.
pub const EXIT_STAFF: i32 = 86;
/// The screen stopped answering.
pub const EXIT_HANG: i32 = 70;
/// No page came up in time.
pub const EXIT_NO_READY: i32 = 71;
/// The safe page was up for [`SAFE_RETRY_S`]: time to try the site again.
pub const EXIT_SAFE_RETRY: i32 = 72;

/// How long safe mode lasts before the site gets another try.
pub const SAFE_RETRY_S: u64 = 600;

/// After this long the launcher forgets earlier crashes.
pub const HEALTHY_RUN_S: u64 = 120;
pub const WINDOW_S: u64 = 600; // crash-loop sliding window
pub const CRASH_LIMIT: usize = 5; // more restarts than this within the window -> safe mode
const SAFE_FAIL_LIMIT: u32 = 3; // failed safe-mode starts in a row -> SafeModeFailed
const BACKOFF_CAP_S: u64 = 60;

/// The payload of a `watchdog.*` log entry.
#[derive(Debug, Clone, PartialEq)]
pub enum WatchdogEvent {
    Restart {
        code: i32,
        backoff_s: u64,
        cause: &'static str,
    },
    Hang,
    SafeMode,
    SafeModeFailed,
}

impl WatchdogEvent {
    pub fn log_event(&self) -> LogEvent {
        match self {
            WatchdogEvent::Restart { .. } => LogEvent::WatchdogRestart,
            WatchdogEvent::Hang => LogEvent::WatchdogHang,
            WatchdogEvent::SafeMode => LogEvent::WatchdogSafeMode,
            WatchdogEvent::SafeModeFailed => LogEvent::WatchdogSafeModeFailed,
        }
    }
}

pub struct Watchdog {
    healthy_run_s: u64,
    safe: bool,
    backoff_s: u64,
    restarts: Vec<u64>, // when, within the sliding window
    safe_fails: u32,
    safe_since: u64,
}

impl Watchdog {
    pub fn new(healthy_run_s: u64) -> Watchdog {
        Watchdog {
            healthy_run_s,
            safe: false,
            backoff_s: 1,
            restarts: Vec::new(),
            safe_fails: 0,
            safe_since: 0,
        }
    }

    /// Whether the next start is a `--safe` one.
    pub fn safe(&self) -> bool {
        self.safe
    }

    /// The app ended with `code` after `ran_s` seconds. Returns what to log, and how many
    /// seconds to wait before the next start.
    pub fn on_exit(&mut self, code: i32, ran_s: u64, now: u64) -> (Vec<WatchdogEvent>, u64) {
        let healthy = ran_s >= self.healthy_run_s && code != EXIT_NO_READY;
        let retry_site = code == EXIT_SAFE_RETRY
            || self.safe && now.saturating_sub(self.safe_since) >= SAFE_RETRY_S;
        if healthy || retry_site {
            *self = Watchdog::new(self.healthy_run_s);
        }

        let wait_s = self.backoff_s;
        self.backoff_s = (wait_s * 2).min(BACKOFF_CAP_S);
        let mut events = Vec::new();
        if code == EXIT_HANG {
            events.push(WatchdogEvent::Hang);
        }
        events.push(WatchdogEvent::Restart {
            code,
            backoff_s: wait_s,
            cause: match code {
                EXIT_HANG => "hang",
                EXIT_NO_READY => "no_ready",
                EXIT_SAFE_RETRY => "safe_retry",
                _ => "exit",
            },
        });

        if self.safe {
            self.safe_fails += 1;
            if self.safe_fails >= SAFE_FAIL_LIMIT {
                events.push(WatchdogEvent::SafeModeFailed);
                self.backoff_s = BACKOFF_CAP_S;
            }
        } else if !retry_site {
            self.restarts.push(now);
            self.restarts.retain(|&t| now.saturating_sub(t) <= WINDOW_S);
            if self.restarts.len() > CRASH_LIMIT {
                self.safe = true;
                self.safe_since = now;
                events.push(WatchdogEvent::SafeMode);
            }
        }
        (events, wait_s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restart(code: i32, backoff_s: u64, cause: &'static str) -> WatchdogEvent {
        WatchdogEvent::Restart {
            code,
            backoff_s,
            cause,
        }
    }

    /// Crashes `n` times, one second apart, and returns the watchdog and the last result.
    fn crash(n: u64) -> (Watchdog, Vec<WatchdogEvent>) {
        let mut w = Watchdog::new(HEALTHY_RUN_S);
        let mut last = Vec::new();
        for now in 1..=n {
            last = w.on_exit(1, 1, now).0;
        }
        (w, last)
    }

    #[test]
    fn each_exit_is_logged_with_its_code_and_its_cause() {
        for (code, cause) in [
            (7, "exit"),
            (139, "exit"),
            (EXIT_NO_READY, "no_ready"),
            (EXIT_SAFE_RETRY, "safe_retry"),
        ] {
            let (events, wait_s) = Watchdog::new(HEALTHY_RUN_S).on_exit(code, 5, 5);
            assert_eq!(events, vec![restart(code, 1, cause)]);
            assert_eq!(wait_s, 1);
        }
    }

    #[test]
    fn a_hang_is_logged_as_a_hang_and_as_one_restart() {
        let (events, _) = Watchdog::new(HEALTHY_RUN_S).on_exit(EXIT_HANG, 5, 5);
        assert_eq!(
            events,
            vec![WatchdogEvent::Hang, restart(EXIT_HANG, 1, "hang")]
        );
    }

    #[test]
    fn the_wait_doubles_up_to_a_minute() {
        let mut w = Watchdog::new(HEALTHY_RUN_S);
        // Far enough apart that the crash-loop window never fills up.
        let waits: Vec<u64> = (1..=8).map(|i| w.on_exit(1, 1, i * 1000).1).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
    }

    #[test]
    fn a_healthy_run_resets_the_wait_and_the_crash_count() {
        let (mut w, _) = crash(5);
        assert_eq!(w.on_exit(1, HEALTHY_RUN_S, 200).1, 1);
        assert!(
            !w.safe(),
            "the five crashes before the healthy run are forgotten"
        );
        // One second short of healthy does not reset anything.
        let (mut w, _) = crash(5);
        w.on_exit(1, HEALTHY_RUN_S - 1, 200);
        assert!(w.safe());
    }

    /// Even when the wait for the first page is longer than a healthy run. An app that never shows a page
    /// must still reach safe mode.
    #[test]
    fn a_start_that_never_showed_a_page_is_not_a_healthy_run() {
        let mut w = Watchdog::new(10);
        for i in 1..=6 {
            w.on_exit(EXIT_NO_READY, 90, i * 90);
        }
        assert!(w.safe());
    }

    #[test]
    fn more_than_five_restarts_in_ten_minutes_enter_safe_mode() {
        let (w, _) = crash(5);
        assert!(!w.safe());
        let (w, last) = crash(6);
        assert!(w.safe());
        assert_eq!(last.last(), Some(&WatchdogEvent::SafeMode));
    }

    #[test]
    fn restarts_spread_over_more_than_ten_minutes_do_not() {
        let mut w = Watchdog::new(HEALTHY_RUN_S);
        for i in 1..=20 {
            w.on_exit(1, 1, i * 121); // never more than five within 600 s
            assert!(!w.safe(), "restart {i}");
        }
    }

    #[test]
    fn three_failed_safe_starts_in_a_row_are_reported_and_slow_down() {
        let (mut w, _) = crash(6);
        for now in [7, 8] {
            let (events, _) = w.on_exit(1, 1, now);
            assert!(!events.contains(&WatchdogEvent::SafeModeFailed));
        }
        let (events, _) = w.on_exit(1, 1, 9);
        assert!(events.contains(&WatchdogEvent::SafeModeFailed));
        assert!(w.safe());
        assert_eq!(w.on_exit(1, 1, 10).1, 60);
    }

    #[test]
    fn a_healthy_run_in_safe_mode_ends_safe_mode() {
        let (mut w, _) = crash(6);
        w.on_exit(1, HEALTHY_RUN_S, 200);
        assert!(!w.safe());
    }

    #[test]
    fn the_site_gets_another_try_after_ten_minutes_of_safe_mode() {
        // The safe page ended itself. A healthy run may be longer than that.
        let mut w = Watchdog::new(3600);
        for now in 1..=6 {
            w.on_exit(1, 1, now);
        }
        assert!(w.safe());
        let (events, wait_s) = w.on_exit(EXIT_SAFE_RETRY, SAFE_RETRY_S, 700);
        assert_eq!(events, vec![restart(EXIT_SAFE_RETRY, 1, "safe_retry")]);
        assert_eq!(wait_s, 1);
        assert!(!w.safe());
        // That restart was planned, so it does not count towards the next safe mode.
        for now in 701..=705 {
            w.on_exit(1, 1, now);
        }
        assert!(!w.safe());
        w.on_exit(1, 1, 706);
        assert!(w.safe());

        // The safe page itself keeps crashing.
        let (mut w, _) = crash(6);
        w.on_exit(1, 1, 6 + SAFE_RETRY_S - 1);
        assert!(w.safe());
        w.on_exit(1, 1, 6 + SAFE_RETRY_S);
        assert!(!w.safe());
    }

    /// The launcher tells these apart by number only.
    #[test]
    fn the_exit_codes_are_distinct() {
        let mut codes = vec![
            EXIT_STAFF,
            EXIT_HANG,
            EXIT_NO_READY,
            EXIT_SAFE_RETRY,
            0,
            1,
            80,
        ];
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), 7);
    }
}
