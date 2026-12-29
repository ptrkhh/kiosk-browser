//! The staff's way to the PIN pad: some quick taps in one place of the screen.
//!
//! Without a `pin_hash` there is no way to the pad at all ([`effective_gesture`]).

use kiosk_core::config::bootstrap::BootstrapExitGesture;
use kiosk_core::config::schema::{ExitGesture, GestureRegion};

/// A tap must land within this many ms of the *N-th-most-recent* tap to count
/// toward the gesture (see `TapCounter`'s rolling, not first-tap-anchored, window).
/// No spec value is pinned for this; 3s is a human-tappable window for the
/// bootstrap default of 7 taps. ponytail: revisit if field feedback says operators
/// need more/less time.
pub const TAP_WINDOW_MS: i64 = 3000;

/// Whether a point (window-relative) lies in `region` of a `w`×`h` window (spec §5.2): a
/// square in that corner, or one in the middle. Its side is 15% of the window's short side,
/// about 160 px at 1080p: easy to hit on purpose, and small enough that quick taps on a
/// page's own buttons rarely land in it.
pub fn in_region(x: f64, y: f64, w: f64, h: f64, region: GestureRegion) -> bool {
    let side = w.min(h) * 0.15;
    let (left, top) = match region {
        GestureRegion::TopLeft => (0.0, 0.0),
        GestureRegion::TopRight => (w - side, 0.0),
        GestureRegion::BottomLeft => (0.0, h - side),
        GestureRegion::BottomRight => (w - side, h - side),
        GestureRegion::Center => ((w - side) / 2.0, (h - side) / 2.0),
    };
    (left..left + side).contains(&x) && (top..top + side).contains(&y)
}

/// Rolling-window tap counter (pure, host-tested). `tap` pushes `now_ms`, retains
/// only hits within `window_ms` of `now_ms` (NOT anchored to the first tap — a slow
/// first tap must fall out of the window on its own rather than permanently
/// anchoring every later tap's countdown to it, the exact P0 bug this is pinned
/// against), and fires (returning `true`, then clearing) once enough hits remain.
#[derive(Debug, Clone)]
pub struct TapCounter {
    taps_needed: usize,
    window_ms: i64,
    hits: Vec<i64>,
}

impl TapCounter {
    pub fn new(taps_needed: u8, window_ms: i64) -> Self {
        Self {
            taps_needed: taps_needed as usize,
            window_ms,
            hits: Vec::new(),
        }
    }

    pub fn tap(&mut self, now_ms: i64) -> bool {
        self.hits.push(now_ms);
        self.hits.retain(|&t| now_ms - t <= self.window_ms);
        if self.hits.len() >= self.taps_needed {
            self.hits.clear();
            true
        } else {
            false
        }
    }
}

/// The exit gesture actually in force right now: remote `input.exit_gesture` wins,
/// else the bootstrap `[exit_gesture]`, else disabled entirely (cfg-12).
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveGesture {
    pub taps: u8,
    pub region: GestureRegion,
    pub pin_hash: String,
}

/// Bootstrap's `[exit_gesture] region` is a free-form ini string (validated only at
/// the point of use), not the typed `GestureRegion` `kiosk-config.json` gets — parsed
/// here with the same default (`top-left`) `bootstrap.rs`'s own parser already
/// falls back to when the key is absent, so an unrecognized value degrades to that
/// default rather than panicking or silently disabling the whole gesture.
fn parse_bootstrap_region(s: &str) -> GestureRegion {
    match s {
        "top-right" => GestureRegion::TopRight,
        "bottom-left" => GestureRegion::BottomLeft,
        "bottom-right" => GestureRegion::BottomRight,
        "center" => GestureRegion::Center,
        _ => GestureRegion::TopLeft,
    }
}

/// Remote wins, else bootstrap, else `None` (gesture disabled — cfg-12, no
/// fail-open). Never called with both `None` treated as "enabled with defaults":
/// absence of configuration IS the disabled state.
pub fn effective_gesture(
    remote: Option<&ExitGesture>,
    bootstrap: Option<&BootstrapExitGesture>,
) -> Option<EffectiveGesture> {
    if let Some(g) = remote {
        // An empty/whitespace remote pin_hash is a misconfiguration, not a reason to
        // fall through to bootstrap: cfg-12 says a source with no usable pin_hash
        // DISABLES the gesture (→ None), logged — the pad must never open with an
        // unverifiable hash. Remote-present still "wins" over bootstrap; it just wins
        // by disabling.
        if g.pin_hash.trim().is_empty() {
            eprintln!(
                "gesture: remote input.exit_gesture has an empty pin_hash (cfg-12: disabled)"
            );
            return None;
        }
        return Some(EffectiveGesture {
            taps: g.taps,
            region: g.region,
            pin_hash: g.pin_hash.clone(),
        });
    }
    let g = bootstrap?;
    // Bootstrap's own parser already drops the section when pin_hash is absent, but an
    // explicitly-empty value would still reach here — same cfg-12 rule applies.
    if g.pin_hash.trim().is_empty() {
        eprintln!("gesture: bootstrap [exit_gesture] has an empty pin_hash (cfg-12: disabled)");
        return None;
    }
    Some(EffectiveGesture {
        taps: g.taps,
        region: parse_bootstrap_region(&g.region),
        pin_hash: g.pin_hash.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- in_region ------------------------------------------------------------

    /// Quick taps on a page's own "+" button must not open the PIN pad.
    #[test]
    fn a_button_well_inside_the_page_is_in_no_region() {
        for region in [
            GestureRegion::TopLeft,
            GestureRegion::TopRight,
            GestureRegion::BottomLeft,
            GestureRegion::BottomRight,
            GestureRegion::Center,
        ] {
            for (x, y) in [(400.0, 300.0), (1500.0, 300.0), (400.0, 800.0)] {
                assert!(
                    !in_region(x, y, 1920.0, 1080.0, region),
                    "{region:?} {x},{y}"
                );
            }
        }
    }

    #[test]
    fn a_corner_is_big_enough_to_hit_on_a_portrait_screen_too() {
        for (w, h) in [(1920.0, 1080.0), (1080.0, 1920.0)] {
            assert!(in_region(100.0, 100.0, w, h, GestureRegion::TopLeft));
            assert!(in_region(
                w - 100.0,
                h - 100.0,
                w,
                h,
                GestureRegion::BottomRight
            ));
            assert!(in_region(
                w / 2.0 + 60.0,
                h / 2.0 - 60.0,
                w,
                h,
                GestureRegion::Center
            ));
        }
    }

    #[test]
    fn top_left_corner() {
        assert!(in_region(10.0, 10.0, 1000.0, 800.0, GestureRegion::TopLeft));
        assert!(!in_region(
            990.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::TopLeft
        ));
    }

    #[test]
    fn top_right_corner() {
        assert!(in_region(
            990.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::TopRight
        ));
        assert!(!in_region(
            10.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::TopRight
        ));
    }

    #[test]
    fn bottom_left_corner() {
        assert!(in_region(
            10.0,
            790.0,
            1000.0,
            800.0,
            GestureRegion::BottomLeft
        ));
        assert!(!in_region(
            10.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::BottomLeft
        ));
    }

    #[test]
    fn bottom_right_corner() {
        assert!(in_region(
            990.0,
            790.0,
            1000.0,
            800.0,
            GestureRegion::BottomRight
        ));
        assert!(!in_region(
            10.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::BottomRight
        ));
    }

    #[test]
    fn center_region_is_in_the_middle() {
        assert!(in_region(
            500.0,
            400.0,
            1000.0,
            800.0,
            GestureRegion::Center
        ));
        assert!(!in_region(10.0, 10.0, 1000.0, 800.0, GestureRegion::Center));
        assert!(!in_region(
            990.0,
            10.0,
            1000.0,
            800.0,
            GestureRegion::Center
        ));
    }

    // ---- TapCounter -------------------------------------------------------------

    #[test]
    fn fewer_than_needed_taps_never_fire() {
        let mut c = TapCounter::new(3, 1000);
        assert!(!c.tap(0));
        assert!(!c.tap(100));
    }

    #[test]
    fn n_taps_within_the_window_fire() {
        let mut c = TapCounter::new(3, 1000);
        assert!(!c.tap(0));
        assert!(!c.tap(100));
        assert!(c.tap(200));
    }

    #[test]
    fn firing_clears_the_counter_for_the_next_gesture() {
        let mut c = TapCounter::new(2, 1000);
        assert!(!c.tap(0));
        assert!(c.tap(1), "2nd tap within the window fires");
        assert!(
            !c.tap(2),
            "one tap right after firing must not immediately re-fire"
        );
        assert!(c.tap(3), "2nd tap of the NEXT gesture fires again");
    }

    #[test]
    fn rolling_window_not_anchored_to_first_tap() {
        // the P0 first-tap-anchor bug
        let mut c = TapCounter::new(3, 1000);
        assert!(!c.tap(0));
        assert!(!c.tap(2000)); // first tap fell out of the window
        assert!(!c.tap(2200));
        assert!(c.tap(2400), "3 taps within the rolling 1000ms window fire");
    }

    // ---- effective_gesture --------------------------------------------------------

    fn remote_gesture() -> ExitGesture {
        ExitGesture {
            taps: 5,
            region: GestureRegion::BottomRight,
            pin_hash: "$remote$".to_string(),
            unknown: Default::default(),
        }
    }

    fn bootstrap_gesture() -> BootstrapExitGesture {
        BootstrapExitGesture {
            pin_hash: "$bootstrap$".to_string(),
            taps: 7,
            region: "top-left".to_string(),
        }
    }

    #[test]
    fn remote_present_wins_over_bootstrap() {
        let g = effective_gesture(Some(&remote_gesture()), Some(&bootstrap_gesture())).unwrap();
        assert_eq!(g.taps, 5);
        assert_eq!(g.region, GestureRegion::BottomRight);
        assert_eq!(g.pin_hash, "$remote$");
    }

    #[test]
    fn only_bootstrap_present_is_used() {
        let g = effective_gesture(None, Some(&bootstrap_gesture())).unwrap();
        assert_eq!(g.taps, 7);
        assert_eq!(g.region, GestureRegion::TopLeft);
        assert_eq!(g.pin_hash, "$bootstrap$");
    }

    #[test]
    fn neither_present_disables_the_gesture() {
        assert!(effective_gesture(None, None).is_none());
    }

    #[test]
    fn empty_remote_pin_hash_disables_the_gesture_and_does_not_fall_through() {
        // cfg-12: a present-but-unusable pin_hash DISABLES the gesture (the pad must
        // never open with an unverifiable hash), and remote-present must not fall
        // through to bootstrap.
        let empty = ExitGesture {
            pin_hash: "  ".to_string(),
            ..remote_gesture()
        };
        assert!(effective_gesture(Some(&empty), Some(&bootstrap_gesture())).is_none());
    }

    #[test]
    fn empty_bootstrap_pin_hash_disables_the_gesture() {
        let empty = BootstrapExitGesture {
            pin_hash: "".to_string(),
            ..bootstrap_gesture()
        };
        assert!(effective_gesture(None, Some(&empty)).is_none());
    }

    // ---- open_pin_pad's no-fail-open guard ----------------------------------------
    // (the AppHandle/window-navigate path itself needs a live Tauri app, so only the
    // None-guard's early-return is host-testable here; see the report for the
    // Windows smoke steps covering the rest.)

    #[test]
    fn bootstrap_region_parses_the_kebab_case_ini_string() {
        assert_eq!(
            super::parse_bootstrap_region("top-left"),
            GestureRegion::TopLeft
        );
        assert_eq!(
            super::parse_bootstrap_region("top-right"),
            GestureRegion::TopRight
        );
        assert_eq!(
            super::parse_bootstrap_region("bottom-left"),
            GestureRegion::BottomLeft
        );
        assert_eq!(
            super::parse_bootstrap_region("bottom-right"),
            GestureRegion::BottomRight
        );
        assert_eq!(
            super::parse_bootstrap_region("center"),
            GestureRegion::Center
        );
        assert_eq!(
            super::parse_bootstrap_region("garbage"),
            GestureRegion::TopLeft,
            "unrecognized value degrades to the same default bootstrap.rs's own parser uses"
        );
    }
}
