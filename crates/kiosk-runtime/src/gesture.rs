//! The staff's way to the PIN pad: some quick taps in one place of the screen.
//!
//! Without a `pin_hash` there is no way to the pad at all ([`effective_gesture`]).

use kiosk_core::config::schema::{GestureRegion, Input};

/// A tap must land within this many ms of the *N-th-most-recent* tap to count
/// toward the gesture (see `TapCounter`'s rolling, not first-tap-anchored, window).
/// No spec value is pinned for this; 3s is a human-tappable window for the
/// default of 7 taps. ponytail: revisit if field feedback says operators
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

/// The staff exit that is switched on.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveGesture {
    pub taps: u8,
    pub region: GestureRegion,
    pub pin_hash: String,
}

/// `None` without a `pin_hash`: then the kiosk has no exit (cfg-12, no fail-open).
pub fn effective_gesture(input: &Input) -> Option<EffectiveGesture> {
    Some(EffectiveGesture {
        taps: input.exit_taps,
        region: input.exit_corner,
        pin_hash: input.pin_hash.clone()?,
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

    #[test]
    fn without_a_pin_there_is_no_exit() {
        let mut input = Input::default();
        assert_eq!(effective_gesture(&input), None);
        input.pin_hash = Some("$h".into());
        let gesture = effective_gesture(&input).unwrap();
        assert_eq!((gesture.taps, gesture.region), (7, GestureRegion::TopLeft));
    }
}
