//! Shortcut blocking (P1-D2b Task 7, spec §7): on Windows, swallows the shortcuts WebView2
//! hands us while it has focus (close tab, new window, print, reload) through
//! `AcceleratorKeyPressed` on the `ICoreWebView2Controller`.
//!
//! **Not a security boundary.** Alt+Tab, the Windows key and other global shortcuts never
//! reach WebView2. A low-level keyboard hook did not stop them either: in the P0 test the
//! Start menu still opened and Alt+F4 still closed the window (README, "input-capture
//! gate"). Only Windows itself can block them, see `packaging/windows/lockdown.md` §3.

/// Modifier-key state at the moment a candidate key was pressed. A small local
/// struct (not a bitflags crate): four bools, no combinators needed beyond
/// equality, so a dependency would be pure overhead here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

// Virtual-key codes for the swallow list (spec §7's explicit list), pinned as raw
// `u32`s (not the `windows` crate's `VIRTUAL_KEY`) so this module's decision table
// stays pure and host-testable on every target, matching `hardening::classify_permission_kind`'s
// same "pin the raw constant, verify against the crate at the one real callsite" convention.
const VK_W: u32 = 0x57;
const VK_N: u32 = 0x4E;
const VK_T: u32 = 0x54;
const VK_P: u32 = 0x50;
const VK_F4: u32 = 0x73;
const VK_F5: u32 = 0x74;
const VK_F11: u32 = 0x7A;
const VK_TAB: u32 = 0x09;
const VK_ESCAPE: u32 = 0x1B;
/// The "Menu"/"Apps" key (the one between right-Alt and right-Ctrl on a full
/// keyboard) — `windows` crate's `VK_APPS`.
const VK_APPS: u32 = 0x5D;
/// `K`, for the technician exit-gesture chord below.
const VK_K: u32 = 0x4B;

/// The pure classification of what to swallow (spec §7's explicit list):
/// Ctrl+W/N/T/P, F5, F11, the standalone Menu/App key, Alt+F4/Tab/Esc, Ctrl+Esc,
/// and ANY Win-key combo (Win alone is already handled by the OS as a chord
/// trigger, so any other key held alongside it is swallowed here too). `false`
/// for ordinary in-page typing (a plain letter, arrow keys, or any key with no
/// swallow-listed modifier combination).
pub fn should_swallow(vk: u32, mods: Modifiers) -> bool {
    // Win+anything: the OS-level "open Start/switch desktop/…" chords. Swallowing
    // every Win combo here is coarser than naming each one individually, but the
    // brief's list is explicitly "Win combos" (plural, unenumerated) — matching
    // that intent beats guessing which subset the operator meant.
    if mods.win {
        return true;
    }
    let only = |m: Modifiers, ctrl: bool, alt: bool, shift: bool| {
        m.ctrl == ctrl && m.alt == alt && m.shift == shift
    };
    match vk {
        VK_W | VK_N | VK_T | VK_P if only(mods, true, false, false) => true, // Ctrl+W/N/T/P
        VK_F5 | VK_F11 if only(mods, false, false, false) => true,           // F5, F11
        VK_APPS => true, // Menu/App key: standalone, no modifier required
        VK_F4 if only(mods, false, true, false) => true, // Alt+F4
        VK_TAB if only(mods, false, true, false) => true, // Alt+Tab
        VK_ESCAPE if only(mods, false, true, false) => true, // Alt+Esc
        VK_ESCAPE if only(mods, true, false, false) => true, // Ctrl+Esc
        _ => false,
    }
}

/// Reserved technician exit-gesture fallback (Ctrl+Alt+Shift+K, spec §3.5). The
/// tap-capture trigger (`gesture::install`) rests on a P0-UNCONFIRMED substitute
/// for a WebView2 pointer-observation API that does not exist in webview2-com-sys
/// 0.38.2 (see that module's doc comment) — this chord is the guaranteed,
/// always-available fallback so a locked-down kiosk is never unexitable even if
/// tap capture silently fails to fire. Deliberately checked INDEPENDENTLY of
/// [`should_swallow`] (never folded into that table): matching here must not
/// swallow the key (a swallow would call `SetHandled` and stop there), and
/// `should_swallow` swallowing it would prevent this from ever being observed at
/// all — the two decisions must never be layered on the same key.
pub fn is_technician_chord(vk: u32, mods: Modifiers) -> bool {
    vk == VK_K && mods.ctrl && mods.alt && mods.shift
}

#[cfg(not(windows))]
fn vk_from_keyval(keyval: gtk::gdk::keys::Key) -> Option<u32> {
    use gtk::gdk::keys::constants as key;

    match keyval {
        key::K | key::k => Some(VK_K),
        _ => None,
    }
}

#[cfg(not(windows))]
fn mods_from_state(state: gtk::gdk::ModifierType) -> Modifiers {
    use gtk::gdk::ModifierType as modifier;

    Modifiers {
        ctrl: state.contains(modifier::CONTROL_MASK),
        alt: state.contains(modifier::MOD1_MASK),
        shift: state.contains(modifier::SHIFT_MASK),
        win: state.intersects(modifier::MOD4_MASK | modifier::SUPER_MASK),
    }
}

#[cfg(windows)]
pub fn install(
    window: &tauri::WebviewWindow,
    app: tauri::AppHandle,
    gesture: Option<crate::gesture::EffectiveGesture>,
) {
    windows_impl::install(window, app, gesture);
}

#[cfg(not(windows))]
pub fn install(
    window: &tauri::WebviewWindow,
    app: tauri::AppHandle,
    gesture: Option<crate::gesture::EffectiveGesture>,
) {
    use gtk::prelude::WidgetExt;

    let Ok(gtk_window) = window.gtk_window() else {
        eprintln!("shortcuts: GTK window unavailable; Linux key observation is disabled");
        return;
    };

    let app_key = app.clone();
    let gesture_key = gesture.clone();
    gtk_window.connect_key_press_event(crate::gesture::observe(
        move |event: &gtk::gdk::EventKey| {
            crate::input::note_activity();
            let Some(vk) = vk_from_keyval(event.keyval()) else {
                return;
            };
            let mods = mods_from_state(event.state());
            if should_swallow(vk, mods) {
                return;
            }
            if is_technician_chord(vk, mods) {
                crate::gesture::open_pin_pad(&app_key, gesture_key.as_ref());
            }
        },
    ));

    // tao 0.35 keeps a press outside the calendar of a date field from it, so it never closed
    // without a real keyboard. Fixed in tao 0.37.
    gtk_window.connect_event(crate::gesture::observe(|event: &gtk::gdk::Event| {
        use gtk::gdk::EventType::{ButtonPress, TouchBegin};
        use gtk::prelude::{Cast, PopoverExt};
        if !matches!(event.event_type(), ButtonPress | TouchBegin) {
            return;
        }
        let Some(open) = gtk::grab_get_current().and_then(|w| w.downcast::<gtk::Popover>().ok())
        else {
            return;
        };
        let pressed = gtk::event_widget(&mut event.clone());
        if !pressed.is_some_and(|widget| widget.is_ancestor(&open)) {
            open.popdown();
        }
    }));

    gtk_window.connect_key_release_event(crate::gesture::observe(|_event: &gtk::gdk::EventKey| {
        crate::input::note_activity();
    }));
}

#[cfg(windows)]
mod windows_impl {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };

    use super::Modifiers;

    /// High bit of `GetKeyState` set = key currently down. A synchronous, per-call
    /// Win32 query (not `GetAsyncKeyState`'s "since last call" semantics) — correct
    /// here because the accelerator handler queries it fresh at the moment it sees a key, not
    /// across polls.
    fn is_down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
        (unsafe { GetKeyState(vk.0 as i32) } as u16 & 0x8000) != 0
    }

    fn current_modifiers() -> Modifiers {
        Modifiers {
            ctrl: is_down(VK_CONTROL),
            alt: is_down(VK_MENU),
            shift: is_down(VK_SHIFT),
            win: is_down(VK_LWIN) || is_down(VK_RWIN),
        }
    }

    /// Subscribes `AcceleratorKeyPressed` on the controller and swallows anything
    /// [`super::should_swallow`] names. Unlike the spike (which checked the raw vk
    /// only, e.g. "W" without actually confirming Ctrl was held), modifier state is
    /// read via `GetKeyState` — `ICoreWebView2AcceleratorKeyPressedEventArgs` carries
    /// no modifier flags of its own (confirmed against webview2-com-sys 0.38.2
    /// bindings.rs: `KeyEventKind`/`VirtualKey`/`KeyEventLParam`/`PhysicalKeyStatus`/
    /// `Handled` are its only members — `PhysicalKeyStatus.IsMenuKeyDown` reports Alt,
    /// but nothing reports Ctrl/Shift/Win), so those three need the Win32 query above.
    pub fn install(
        window: &tauri::WebviewWindow,
        app: tauri::AppHandle,
        gesture: Option<crate::gesture::EffectiveGesture>,
    ) {
        let result = window.with_webview(move |platform_webview| unsafe {
            use webview2_com::AcceleratorKeyPressedEventHandler;
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2AcceleratorKeyPressedEventArgs, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
                COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
            };

            let controller = platform_webview.controller();
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(
                move |_controller,
                      args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>|
                      -> windows::core::Result<()> {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
                    args.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut vk: u32 = 0;
                    args.VirtualKey(&mut vk)?;
                    let mods = current_modifiers();
                    if super::should_swallow(vk, mods) {
                        args.SetHandled(true)?;
                    } else if super::is_technician_chord(vk, mods) {
                        // Deliberately NOT `SetHandled` — see `is_technician_chord`'s
                        // doc comment on why this must stay independent of the
                        // swallow table.
                        crate::gesture::open_pin_pad(&app, gesture.as_ref());
                    }
                    Ok(())
                },
            ));
            // webview2-com-sys 0.38.2: `add_AcceleratorKeyPressed`'s token out-param
            // is a raw `*mut i64` — same Win32-interop shape as every other
            // `add_*`/i64-token pairing in this crate (nav.rs, hardening.rs).
            let mut token: i64 = 0;
            if let Err(e) = controller.add_AcceleratorKeyPressed(&handler, &mut token) {
                eprintln!("shortcuts: add_AcceleratorKeyPressed failed, accelerator swallow will never run: {e}");
            }
        });
        if let Err(e) = result {
            eprintln!("shortcuts: with_webview failed, accelerator swallow will never run: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{should_swallow, Modifiers};

    #[cfg(not(windows))]
    mod keyval_map {
        use super::super::*;
        use gtk::gdk::keys::constants as key;
        use gtk::gdk::ModifierType;

        #[test]
        fn both_cases_of_k_map_to_vk_k() {
            assert_eq!(vk_from_keyval(key::K), Some(VK_K));
            assert_eq!(vk_from_keyval(key::k), Some(VK_K));
        }

        #[test]
        fn every_other_key_maps_to_none() {
            assert_eq!(vk_from_keyval(key::a), None);
            assert_eq!(vk_from_keyval(key::F5), None);
            assert_eq!(vk_from_keyval(key::Escape), None);
        }

        #[test]
        fn the_chord_modifiers_map_from_gdk_state() {
            let state =
                ModifierType::CONTROL_MASK | ModifierType::MOD1_MASK | ModifierType::SHIFT_MASK;
            let mapped = mods_from_state(state);
            assert!(mapped.ctrl && mapped.alt && mapped.shift && !mapped.win);
            assert!(is_technician_chord(VK_K, mapped));
        }

        #[test]
        fn super_and_mod4_both_read_as_win() {
            assert!(mods_from_state(ModifierType::MOD4_MASK).win);
            assert!(mods_from_state(ModifierType::SUPER_MASK).win);
        }
    }

    fn mods(ctrl: bool, alt: bool, shift: bool, win: bool) -> Modifiers {
        Modifiers {
            ctrl,
            alt,
            shift,
            win,
        }
    }

    fn none() -> Modifiers {
        Modifiers::default()
    }

    // ---- swallow-list table (spec §7's explicit list) -----------------------------

    #[test]
    fn ctrl_w_is_swallowed() {
        assert!(should_swallow(0x57, mods(true, false, false, false)));
    }

    #[test]
    fn ctrl_n_is_swallowed() {
        assert!(should_swallow(0x4E, mods(true, false, false, false)));
    }

    #[test]
    fn ctrl_t_is_swallowed() {
        assert!(should_swallow(0x54, mods(true, false, false, false)));
    }

    #[test]
    fn ctrl_p_is_swallowed() {
        assert!(should_swallow(0x50, mods(true, false, false, false)));
    }

    #[test]
    fn f5_with_no_modifiers_is_swallowed() {
        assert!(should_swallow(0x74, none()));
    }

    #[test]
    fn f11_with_no_modifiers_is_swallowed() {
        assert!(should_swallow(0x7A, none()));
    }

    #[test]
    fn app_menu_key_is_swallowed_standalone() {
        assert!(should_swallow(0x5D, none()));
    }

    #[test]
    fn alt_f4_is_swallowed() {
        assert!(should_swallow(0x73, mods(false, true, false, false)));
    }

    #[test]
    fn alt_tab_is_swallowed() {
        assert!(should_swallow(0x09, mods(false, true, false, false)));
    }

    #[test]
    fn alt_esc_is_swallowed() {
        assert!(should_swallow(0x1B, mods(false, true, false, false)));
    }

    #[test]
    fn ctrl_esc_is_swallowed() {
        assert!(should_swallow(0x1B, mods(true, false, false, false)));
    }

    #[test]
    fn win_plus_anything_is_swallowed() {
        assert!(should_swallow(
            0x44, /* D */
            mods(false, false, false, true)
        ));
        assert!(should_swallow(
            0x45, /* E */
            mods(false, false, false, true)
        ));
        assert!(should_swallow(0x00, mods(false, false, false, true)));
    }

    // ---- false: ordinary keys / in-page typing -------------------------------------

    #[test]
    fn a_plain_letter_with_no_modifiers_is_never_swallowed() {
        assert!(!should_swallow(0x41 /* A */, none()));
    }

    #[test]
    fn arrow_keys_are_never_swallowed() {
        assert!(!should_swallow(0x25, none())); // VK_LEFT
        assert!(!should_swallow(0x26, none())); // VK_UP
        assert!(!should_swallow(0x27, none())); // VK_RIGHT
        assert!(!should_swallow(0x28, none())); // VK_DOWN
    }

    #[test]
    fn ctrl_w_without_ctrl_actually_held_is_not_swallowed() {
        // The exact gap the P0 spike had (checked vk only, never confirmed the
        // modifier) — pinned here so it can never regress.
        assert!(!should_swallow(0x57, none()));
    }

    #[test]
    fn f5_with_ctrl_held_is_not_the_same_shortcut() {
        assert!(!should_swallow(0x74, mods(true, false, false, false)));
    }

    #[test]
    fn plain_tab_with_no_modifiers_is_in_page_navigation_not_swallowed() {
        assert!(!should_swallow(0x09, none()));
    }

    #[test]
    fn plain_escape_with_no_modifiers_is_not_swallowed() {
        assert!(!should_swallow(0x1B, none()));
    }

    // ---- technician exit-gesture chord (P1-D2c Task 4, spec §3.5) ------------------

    #[test]
    fn ctrl_alt_shift_k_is_the_technician_chord() {
        assert!(super::is_technician_chord(
            0x4B,
            mods(true, true, true, false)
        ));
    }

    #[test]
    fn technician_chord_is_matched_but_never_swallowed() {
        // The two decisions are deliberately independent (see `is_technician_chord`'s
        // doc comment) — this pins that a device is never locked out of BOTH at once.
        let m = mods(true, true, true, false);
        assert!(super::is_technician_chord(0x4B, m));
        assert!(!should_swallow(0x4B, m));
    }

    #[test]
    fn missing_a_modifier_is_not_the_technician_chord() {
        assert!(!super::is_technician_chord(
            0x4B,
            mods(true, true, false, false)
        ));
        assert!(!super::is_technician_chord(
            0x4B,
            mods(false, true, true, false)
        ));
        assert!(!super::is_technician_chord(
            0x4B,
            mods(true, false, true, false)
        ));
    }

    #[test]
    fn plain_k_is_not_the_technician_chord() {
        assert!(!super::is_technician_chord(0x4B, none()));
    }
}
