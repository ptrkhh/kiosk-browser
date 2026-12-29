//! Exit-gesture triggers (P1-D2c Task 4, spec §3.5/§5.2): opens the technician PIN
//! pad (Task 5 builds `pinpad.html` itself — navigating there is correct even
//! before that page exists) via TWO independent paths:
//!
//! 1. **N taps in a configured screen corner** ([`install`]'s native `WH_MOUSE_LL`
//!    hook, Windows-only) — see that module's doc comment for the P0-UNCONFIRMED
//!    caveat: webview2-com-sys 0.38.2 exposes no pointer-observation event at all
//!    (only `SendMouseInput`, for *injecting* into a composition controller), so
//!    this uses a low-level mouse hook. Tauri #13919: Windows can
//!    silently stop delivering this hook's callbacks while WebView2 holds focus.
//! 2. **A reserved technician keyboard chord** (`shortcuts.rs`'s
//!    `is_technician_chord`, matched but deliberately NOT swallowed by
//!    `should_swallow`) — the guaranteed fallback for path 1's P0-unconfirmed
//!    reliability, so a locked-down device is never unexitable (spec §3.5).
//!
//! **No fail-open (cfg-12).** [`effective_gesture`] returns `None` when neither
//! remote `input.exit_gesture` nor bootstrap `[exit_gesture]` is configured — the
//! gesture is DISABLED in that case: [`open_pin_pad`] and the tap-capture hook both
//! no-op. A missing/empty `pin_hash` never reaches this module without a
//! `BootstrapExitGesture`/`ExitGesture` value to carry it, so it can never grant a
//! no-PIN exit here; PIN verification itself is Task 5's job (this module only
//! opens the pad, it never verifies anything).

pub use kiosk_runtime::gesture::{
    effective_gesture, in_region, EffectiveGesture, TapCounter, TAP_WINDOW_MS,
};
use tauri::Manager;

/// Navigates the webview to the bundled PIN pad (Task 5 builds `pinpad.html`;
/// navigating there now is correct even before that page exists). Guards the
/// no-fail-open rule (cfg-12): if `gesture` is `None` the whole exit gesture is
/// disabled, so this does nothing — called from EITHER trigger path, so both are
/// covered by the one guard here rather than each needing their own copy.
pub fn open_pin_pad(app: &tauri::AppHandle, gesture: Option<&EffectiveGesture>) {
    if gesture.is_none() {
        eprintln!("gesture: exit gesture not configured (cfg-12: disabled); open_pin_pad no-op");
        return;
    }
    let Some(window) = app.get_webview_window(crate::WINDOW_LABEL) else {
        eprintln!(
            "gesture: window {:?} missing, cannot open pin pad",
            crate::WINDOW_LABEL
        );
        return;
    };
    let url = crate::bundled_url("pinpad.html");
    match url.parse() {
        Ok(parsed) => {
            if let Err(e) = window.navigate(parsed) {
                eprintln!("gesture: navigate({url}) failed: {e}");
            }
        }
        Err(e) => eprintln!("gesture: {url:?} is not a valid URL: {e}"),
    }
}

#[cfg(not(windows))]
pub(crate) fn observe<W, E>(f: impl Fn(&E) + 'static) -> impl Fn(&W, &E) -> gtk::glib::Propagation {
    move |_widget, event| {
        f(event);
        gtk::glib::Propagation::Proceed
    }
}

#[cfg(windows)]
pub fn install(
    window: &tauri::WebviewWindow,
    app: tauri::AppHandle,
    gesture: Option<EffectiveGesture>,
) {
    windows_impl::install(window, app, gesture);
}

#[cfg(not(windows))]
pub fn install(
    window: &tauri::WebviewWindow,
    app: tauri::AppHandle,
    gesture: Option<EffectiveGesture>,
) {
    linux_impl::install(window, app, gesture);
}

#[cfg(not(windows))]
mod linux_impl {
    use gtk::{gdk, prelude::*};
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{in_region, now_ms, EffectiveGesture, TapCounter, TAP_WINDOW_MS};

    fn fire_if_tap(
        state: &Rc<RefCell<Option<(TapCounter, EffectiveGesture)>>>,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Option<EffectiveGesture> {
        let fired = {
            let mut state = state.borrow_mut();
            let (counter, gesture) = state.as_mut()?;
            in_region(x, y, width, height, gesture.region) && counter.tap(now_ms())
        };
        fired.then(|| {
            state
                .borrow()
                .as_ref()
                .expect("gesture state exists")
                .1
                .clone()
        })
    }

    pub fn install(
        window: &tauri::WebviewWindow,
        app: tauri::AppHandle,
        gesture: Option<EffectiveGesture>,
    ) {
        let result = window.with_webview(move |platform_webview| {
            let webview = platform_webview.inner();
            let state =
                Rc::new(RefCell::new(gesture.map(|gesture| {
                    (TapCounter::new(gesture.taps, TAP_WINDOW_MS), gesture)
                })));
            webview.add_events(
                gdk::EventMask::BUTTON_PRESS_MASK
                    | gdk::EventMask::TOUCH_MASK
                    | gdk::EventMask::POINTER_MOTION_MASK
                    | gdk::EventMask::SCROLL_MASK,
            );

            let state_button = state.clone();
            let app_button = app.clone();
            let webview_button = webview.clone();
            webview.connect_button_press_event(super::observe(move |event: &gdk::EventButton| {
                crate::input::note_activity();
                if event.is_pointer_emulated() || event.button() != 1 {
                    return;
                }
                let (x, y) = event.position();
                let width = webview_button.allocated_width() as f64;
                let height = webview_button.allocated_height() as f64;
                if let Some(gesture) = fire_if_tap(&state_button, x, y, width, height) {
                    super::open_pin_pad(&app_button, Some(&gesture));
                }
            }));

            let state_touch = state.clone();
            let app_touch = app.clone();
            let webview_touch = webview.clone();
            webview.connect_touch_event(super::observe(move |event: &gdk::Event| {
                crate::input::note_activity();
                if event.is_pointer_emulated() || event.event_type() != gdk::EventType::TouchBegin {
                    return;
                }
                let Some(touch) = event.downcast_ref::<gdk::EventTouch>() else {
                    return;
                };
                let (x, y) = touch.position();
                let width = webview_touch.allocated_width() as f64;
                let height = webview_touch.allocated_height() as f64;
                if let Some(gesture) = fire_if_tap(&state_touch, x, y, width, height) {
                    super::open_pin_pad(&app_touch, Some(&gesture));
                }
            }));

            webview.connect_motion_notify_event(super::observe(|_event: &gdk::EventMotion| {
                crate::input::note_activity();
            }));
            webview.connect_scroll_event(super::observe(|_event: &gdk::EventScroll| {
                crate::input::note_activity();
            }));

            // PF-04: claim pinch sequences at capture phase so WebKit never turns a
            // two-finger gesture into browser zoom/navigation.
            let zoom = gtk::GestureZoom::new(&webview);
            zoom.set_propagation_phase(gtk::PropagationPhase::Capture);
            zoom.connect_scale_changed(|gesture, _scale| {
                let _ = gesture.set_state(gtk::EventSequenceState::Claimed);
            });
            std::mem::forget(zoom);
        });
        if let Err(error) = result {
            eprintln!("gesture: Linux GTK input observation install failed: {error}");
        }
    }
}

#[cfg(not(windows))]
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(windows)]
mod windows_impl {
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, MSG,
        MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_LBUTTONDOWN,
    };

    use super::{in_region, EffectiveGesture, TapCounter, TAP_WINDOW_MS};

    struct HookState {
        app: tauri::AppHandle,
        window: tauri::WebviewWindow,
        gesture: EffectiveGesture,
        counter: TapCounter,
    }

    // `SetWindowsHookExW`'s callback must be a plain `extern "system" fn` (no
    // captures — same constraint `shortcuts.rs`'s `kb_hook` already documents), so
    // the per-tap state that DOES need to persist across calls lives in this static
    // instead of a closure. Set once by `install`, read by every hook invocation.
    static HOOK_STATE: OnceLock<Mutex<HookState>> = OnceLock::new();

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    /// Vector: `WH_MOUSE_LL` (P0-UNCONFIRMED substitute — see module doc comment;
    /// webview2-com-sys 0.38.2 has no pointer-observation event to hang this on
    /// instead). Converts the hook's screen-coordinate `pt` to window-relative
    /// coordinates via the live window position/size, then routes through the same
    /// pure `in_region`/`TapCounter` this module host-tests. NOT a security
    /// boundary, best-effort only: it can silently stop firing while WebView2 holds focus
    /// (Tauri #13919).
    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && wparam.0 as u32 == WM_LBUTTONDOWN {
            if let Some(state) = HOOK_STATE.get() {
                let fired = if let Ok(mut s) = state.lock() {
                    let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                    match (s.window.outer_position(), s.window.inner_size()) {
                        (Ok(pos), Ok(size)) => {
                            let x = (ms.pt.x - pos.x) as f64;
                            let y = (ms.pt.y - pos.y) as f64;
                            let (w, h) = (size.width as f64, size.height as f64);
                            let inside_window = x >= 0.0 && y >= 0.0 && x < w && y < h;
                            if inside_window && in_region(x, y, w, h, s.gesture.region) {
                                s.counter.tap(now_ms())
                            } else {
                                false
                            }
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                if fired {
                    // Lock already released (the `if let Ok(mut s) = ...` guard's scope
                    // ended above) before this reaches into `open_pin_pad`, which itself
                    // calls into the Tauri runtime — never call that while still holding
                    // the mutex.
                    if let Some(state) = HOOK_STATE.get() {
                        if let Ok(s) = state.lock() {
                            let app = s.app.clone();
                            let gesture = s.gesture.clone();
                            drop(s);
                            super::open_pin_pad(&app, Some(&gesture));
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// Runs `WH_MOUSE_LL` on its own dedicated OS thread with its own message pump:
    /// a low-level hook's callbacks are delivered by pumping messages on the
    /// installing thread, which must never be the Tauri/WebView2 UI thread.
    pub fn install(
        window: &tauri::WebviewWindow,
        app: tauri::AppHandle,
        gesture: Option<EffectiveGesture>,
    ) {
        let Some(gesture) = gesture else {
            eprintln!("gesture: exit gesture not configured (cfg-12); tap capture disabled");
            return;
        };
        let taps = gesture.taps;
        let state = HookState {
            app,
            window: window.clone(),
            gesture,
            counter: TapCounter::new(taps, TAP_WINDOW_MS),
        };
        if HOOK_STATE.set(Mutex::new(state)).is_err() {
            eprintln!("gesture: install called more than once; ignoring the second call");
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("gesture-mouse-hook".into())
            .spawn(|| unsafe {
                let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
                if hook.is_err() {
                    eprintln!("gesture: SetWindowsHookExW(WH_MOUSE_LL) failed; tap capture will never fire (the technician chord fallback still works)");
                    return;
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
        if let Err(e) = spawned {
            eprintln!("gesture: failed to spawn the WH_MOUSE_LL thread: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn observe_always_proceeds_after_observing() {
        let seen = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen_by_handler = seen.clone();
        let handler = observe(move |value: &u8| {
            seen_by_handler.set(*value == 7);
        });
        assert_eq!(handler(&(), &7), gtk::glib::Propagation::Proceed);
        assert!(seen.get());
    }
}
