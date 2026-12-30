//! Exit-gesture triggers (spec §3.5/§5.2): opens the technician PIN pad via TWO independent paths:
//!
//! 1. **N taps in a configured screen corner** ([`install`]). WebView2 has no event for them, but
//!    Windows tells every parent window about a press in a child window (`WM_PARENTNOTIFY`), also
//!    when the child belongs to WebView2's own process. A mouse hook (`WH_MOUSE_LL`) is not enough:
//!    WebView2 takes touch as pointer input, so Windows never makes mouse messages from it.
//! 2. **A reserved technician keyboard chord** (`shortcuts.rs`'s `is_technician_chord`, matched but
//!    deliberately NOT swallowed by `should_swallow`).
//!
//! **No fail-open (cfg-12).** [`effective_gesture`] returns `None` when
//! `kiosk.ini` has no `pin` — the
//! gesture is DISABLED in that case: [`open_pin_pad`] and the tap capture both
//! no-op. This module only opens the pad, it never verifies anything.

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

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(windows)]
mod windows_impl {
    use std::cell::RefCell;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, WM_LBUTTONDOWN, WM_PARENTNOTIFY, WM_POINTERDOWN,
    };

    use super::{in_region, now_ms, EffectiveGesture, TapCounter, TAP_WINDOW_MS};
    use kiosk_core::config::schema::GestureRegion;

    struct Taps {
        counter: TapCounter,
        region: GestureRegion,
        open: Box<dyn Fn()>,
    }

    unsafe extern "system" fn on_message(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        taps: usize,
    ) -> LRESULT {
        let press = (wparam.0 & 0xffff) as u32;
        if message == WM_PARENTNOTIFY && matches!(press, WM_LBUTTONDOWN | WM_POINTERDOWN) {
            let mut at = POINT {
                x: i32::from(lparam.0 as i16),
                y: i32::from((lparam.0 >> 16) as i16),
            };
            // Measured: a mouse click comes with its place in this window, a finger on the screen.
            if press == WM_POINTERDOWN {
                let _ = ScreenToClient(hwnd, &mut at);
            }
            let mut size = RECT::default();
            let _ = GetClientRect(hwnd, &mut size);
            // Safety: `count_taps` made this pointer and never frees it.
            let mut taps = (*(taps as *const RefCell<Taps>)).borrow_mut();
            let (x, y) = (f64::from(at.x), f64::from(at.y));
            let (w, h) = (f64::from(size.right), f64::from(size.bottom));
            if in_region(x, y, w, h, taps.region) && taps.counter.tap(now_ms()) {
                (taps.open)();
            }
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }

    /// Calls `open` after the taps of `gesture`, by mouse, finger or pen. Only for the thread of
    /// the window. `open` must not call into WebView2 itself: COM refuses that while a message
    /// from another process is being handled.
    fn count_taps(hwnd: HWND, gesture: &EffectiveGesture, open: Box<dyn Fn()>) -> bool {
        let taps = Box::new(RefCell::new(Taps {
            counter: TapCounter::new(gesture.taps, TAP_WINDOW_MS),
            region: gesture.region,
            open,
        }));
        // Leaked on purpose: the window lives as long as the app.
        let taps = Box::into_raw(taps) as usize;
        // Safety: `on_message` has the right signature, and `taps` stays valid.
        unsafe { SetWindowSubclass(hwnd, Some(on_message), 1, taps) }.as_bool()
    }

    pub fn install(
        window: &tauri::WebviewWindow,
        app: tauri::AppHandle,
        gesture: Option<EffectiveGesture>,
    ) {
        let Some(gesture) = gesture else {
            eprintln!("gesture: exit gesture not configured (cfg-12); tap capture disabled");
            return;
        };
        let opened = gesture.clone();
        let open = move || {
            let (app, gesture) = (app.clone(), opened.clone());
            tauri::async_runtime::spawn(async move { super::open_pin_pad(&app, Some(&gesture)) });
        };
        let installed = window
            .hwnd()
            .is_ok_and(|hwnd| count_taps(hwnd, &gesture, Box::new(open)));
        if !installed {
            eprintln!(
                "gesture: taps cannot be counted; only the technician chord opens the PIN pad"
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{cell::Cell, rc::Rc};
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, SendMessageW, WM_RBUTTONDOWN, WS_POPUP,
        };

        /// What Windows sends for a mouse and for a touch screen, as measured with WebView2.
        #[test]
        fn mouse_and_touch_both_open_the_pin_pad() {
            let hwnd = unsafe {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!("tap test"),
                    WS_POPUP,
                    300,
                    200,
                    1000,
                    800,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            let gesture = EffectiveGesture {
                taps: 3,
                region: GestureRegion::TopLeft,
                pin: "4291".into(),
            };
            let opened = Rc::new(Cell::new(0));
            let count = opened.clone();
            assert!(count_taps(
                hwnd,
                &gesture,
                Box::new(move || count.set(count.get() + 1))
            ));
            let three = |press: u32, x: isize, y: isize| {
                for finger in 1..=3 {
                    let what = WPARAM(finger << 16 | press as usize);
                    let place = LPARAM(y << 16 | x);
                    unsafe { SendMessageW(hwnd, WM_PARENTNOTIFY, Some(what), Some(place)) };
                }
                opened.replace(0)
            };
            assert_eq!(three(WM_LBUTTONDOWN, 60, 60), 1, "mouse");
            assert_eq!(three(WM_POINTERDOWN, 360, 260), 1, "touch");
            assert_eq!(three(WM_POINTERDOWN, 60, 60), 0, "touch beside the window");
            assert_eq!(three(WM_LBUTTONDOWN, 360, 260), 0, "mouse in the page");
            assert_eq!(three(WM_RBUTTONDOWN, 60, 60), 0, "right mouse button");
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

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
