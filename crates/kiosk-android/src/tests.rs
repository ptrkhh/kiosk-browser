use super::*;
use std::sync::mpsc::{channel, Receiver};

struct Started {
    kiosk: Kiosk,
    view: View,
    commands: Receiver<(String, String)>,
    _dir: tempfile::TempDir,
}

fn start(settings: &str) -> Started {
    let dir = tempfile::tempdir().unwrap();
    let ini = format!("url = http://127.0.0.1:9/home\npin = 1234\nexit_taps = 3\n{settings}\n");
    std::fs::write(dir.path().join("kiosk.ini"), ini).unwrap();
    let (tx, commands) = channel();
    let screen: Screen = Arc::new(move |command, url| {
        let _ = tx.send((command.to_string(), url.to_string()));
    });
    let (kiosk, view) = Kiosk::start(dir.path(), dir.path(), "tablet-1", screen);
    Started {
        kiosk,
        view,
        commands,
        _dir: dir,
    }
}

impl Started {
    fn next(&self) -> (String, String) {
        self.commands.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    /// The start: the last visitor's data is deleted, then the site opens at this address.
    fn opens(&self) -> String {
        assert_eq!(self.next().0, "blank");
        assert_eq!(self.next().0, "clear");
        self.kiosk.event("cleared");
        let (command, url) = self.next();
        assert_eq!(command, "site");
        url
    }
}

#[test]
fn opens_the_site_and_shows_the_offline_video_when_it_fails() {
    let started = start("zoom = 1.5");
    assert_eq!(started.view.error, None);
    assert_eq!(started.view.device_id, "tablet-1");
    assert_eq!(started.view.zoom, 1.5);
    assert!(started.view.clear_data);
    let home = "http://127.0.0.1:9/home".to_string();
    assert_eq!(started.opens(), home);
    started.kiosk.event("failed");
    assert_eq!(started.next().0, "offline");
}

#[test]
fn broken_settings_show_the_error_and_never_the_site() {
    let started = start("zoom = 9");
    let error = started.view.error.as_deref().unwrap();
    assert!(error.contains("kiosk.ini"), "{error}");
    let command = started.commands.recv_timeout(Duration::from_millis(500));
    assert!(command.is_err(), "{command:?}");
    // The staff can still leave.
    assert!(matches!(started.kiosk.verify_pin("1234"), PinResult::Ok));
}

#[test]
fn only_allowed_addresses_open_and_load() {
    let kiosk = start("").kiosk;
    assert!(kiosk.allowed("http://127.0.0.1:9/other", true));
    assert!(kiosk.allowed("http://127.0.0.1:9/a.js", false));
    assert!(kiosk.allowed("data:image/png;base64,AA==", false));
    assert!(!kiosk.allowed("https://example.com/", true));
    assert!(!kiosk.allowed("https://example.com/a.js", false));
}

/// The idle timer stands still while the tablet sleeps, so the next visitor would see the last one's page.
#[test]
fn a_sleeping_tablet_forgets_the_visitor_unless_the_reset_is_off() {
    let started = start("");
    started.opens();
    started.kiosk.event("slept");
    assert_eq!(started.next().0, "blank");
    assert_eq!(started.next().0, "clear");

    let started = start("idle_reset_seconds = 0");
    started.opens();
    started.kiosk.event("slept");
    let command = started.commands.recv_timeout(Duration::from_millis(500));
    assert!(command.is_err(), "{command:?}");
}

/// A tablet can switch its network off while it sleeps.
#[test]
fn a_tablet_that_wakes_up_with_the_offline_video_tries_the_site_at_once() {
    let started = start("");
    let home = started.opens();
    started.kiosk.event("shown");
    started.kiosk.event("woke");
    let command = started.commands.recv_timeout(Duration::from_millis(500));
    assert!(command.is_err(), "the site stays: {command:?}");
    started.kiosk.event("failed");
    assert_eq!(started.next().0, "offline");
    started.kiosk.event("woke");
    assert_eq!(started.next(), ("site".to_string(), home));
}

/// Another app would come up over the kiosk.
#[test]
fn the_scheme_list_opens_no_other_app() {
    let kiosk = start("scheme_allowlist = tel").kiosk;
    assert!(!kiosk.allowed("tel:123", true));
}

#[test]
fn quick_taps_in_the_corner_ask_for_the_pin() {
    let kiosk = start("").kiosk;
    let corner = || kiosk.tap(10.0, 10.0, 1280.0, 800.0);
    assert!(!corner());
    assert!(!kiosk.tap(640.0, 400.0, 1280.0, 800.0));
    assert!(!corner());
    assert!(corner());
    assert!(matches!(kiosk.verify_pin("0000"), PinResult::Rejected));
    assert!(matches!(kiosk.verify_pin("1234"), PinResult::Ok));
}

#[test]
fn many_starts_in_a_short_time_are_a_crash_loop() {
    let dir = tempfile::tempdir().unwrap();
    let starts = (0..CRASH_LIMIT as i64 + 1).map(|i| crash_loop(dir.path(), 1000 + i));
    let starts: Vec<bool> = starts.collect();
    assert!(starts[CRASH_LIMIT]);
    assert!(!starts[..CRASH_LIMIT].contains(&true), "{starts:?}");
    assert!(!crash_loop(dir.path(), 2000 + WINDOW_S as i64));
    // A clock that was wrong before does not count as many starts.
    assert!(!crash_loop(dir.path(), 500));
}

#[test]
fn settings_typed_on_the_tablet_are_checked_first() {
    let dir = tempfile::tempdir().unwrap();
    let ini = dir.path().join("new.ini");
    std::fs::write(&ini, "url = example.com\n").unwrap();
    assert!(problem(&ini).unwrap().contains("https://"));
    // No name for the device: Android has one.
    std::fs::write(&ini, include_str!("../../../dist-template/kiosk.ini")).unwrap();
    assert_eq!(problem(&ini), None);
}
