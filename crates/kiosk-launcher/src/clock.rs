//! The launcher's two clocks.
//!
//! Everything the watchdog measures (how long the app ran, the crash-loop window) runs on [`now`], which
//! ignores changes to the date and time: a corrected clock must not look like a
//! healthy run or a crash loop. [`wall_clock`] is only for dates that people read.

use std::sync::LazyLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Seconds on a monotonic clock, counted from the first call in this process.
pub fn now() -> u64 {
    START.elapsed().as_secs()
}

/// Current unix time in seconds. Never panics: a dead/misconfigured RTC
/// that reports a pre-epoch time yields `0` rather than crashing the
/// launcher.
pub fn wall_clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `now` is an uptime, not a date: that is what makes it immune to clock changes.
    #[test]
    fn now_counts_from_process_start_not_from_1970() {
        assert!(now() < 86_400, "got {}", now());
        assert!(wall_clock() > 1_600_000_000);
    }
}
