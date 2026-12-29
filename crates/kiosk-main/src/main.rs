#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

mod boot;
mod clear;
mod cli;
mod credential_acl;
mod driver;
mod effect;
mod egress;
mod gesture;
mod hardening;
mod health;
mod idle;
mod inject;
mod maintenance;
mod media;
mod nav;
mod nav_policy;
mod pinpad;
mod probe;
mod recovery;
mod retry;
mod scheme_guard;
mod selfwatch;
mod shortcuts;
mod telemetry;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use driver::{Driver, EffectSink};
use effect::PageTarget;
use kiosk_core::app::state::{Effect, Event as AppEvent, Machine};
use kiosk_core::logging::auth::ServiceAccount;
use kiosk_core::logging::time::TrustedClock;
use kiosk_core::net::prober::Prober;
use kiosk_core::net::reach::resolve_probe_url;
use nav_policy::{NavPolicy, SharedNavPolicy};
use sysinfo::{Disks, System};
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

const WINDOW_LABEL: &str = "kiosk";
const OFFLINE_VIDEO: &str = "kiosk-offline.mp4";
const SCREENSAVER_VIDEO: &str = "kiosk-screensaver.mp4";

/// The app origin for bundled pages. Windows/`wry` cannot navigate the top-level frame
/// to a custom scheme, so Tauri serves bundled assets at an `http://` host there; on
/// Linux/WebKitGTK the origin is the literal custom scheme. Same compile-time switch
/// Tauri uses internally (`tauri-2.11.5/src/manager/mod.rs:340-345`,
/// `AppManager::tauri_protocol_url`).
const APP_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// Generous relative to the event rate (one per probe flip / site retry / navigation);
/// sized so a burst never makes `try_send` the reason an `AppEvent` is dropped.
const EVENT_CHANNEL_CAPACITY: usize = 64;

/// The state machine's queue, with the boot event already in it. No other task can get in
/// front: an idle reset that arrives first would be dropped.
fn event_channel(first: AppEvent) -> (mpsc::Sender<AppEvent>, mpsc::Receiver<AppEvent>) {
    let (tx, rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
    tx.try_send(first).expect("a new queue has room");
    (tx, rx)
}

#[cfg(test)]
mod command_tests {
    /// Tauri refuses a command that is missing in either list, and only the page notices.
    #[test]
    fn the_bundled_pages_may_use_every_command() {
        for command in ["verify_pin", "media_error", "wake"] {
            let build = include_str!("../build.rs");
            assert!(build.contains(&format!("\"{command}\"")), "{command}");
            let allowed = include_str!("../capabilities/default.json");
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(allowed.contains(&permission), "{permission}");
        }
    }
}

#[cfg(test)]
mod event_channel_tests {
    use super::*;

    #[test]
    fn the_boot_event_is_ahead_of_anything_a_task_sends() {
        let boot = AppEvent::ConfigApplied {
            url: "https://home.test/".into(),
        };
        let (tx, mut rx) = event_channel(boot.clone());
        tx.try_send(AppEvent::IdleExpired).unwrap();
        assert_eq!(rx.try_recv(), Ok(boot));
        assert_eq!(rx.try_recv(), Ok(AppEvent::IdleExpired));
    }
}

fn bundled_url(page: &str) -> String {
    format!("{APP_ORIGIN}/{page}")
}

/// `offline.html` with one of the two videos. On Linux it gets the video's `file://` address:
/// WebKitGTK's player cannot read a custom scheme. `hardening::apply` lets the bundled pages,
/// and only them, open files.
fn video_url(config_dir: &Path, video: &str) -> String {
    let page = bundled_url("offline.html");
    let address = if cfg!(windows) {
        format!("http://kioskasset.localhost/{video}")
    } else {
        match std::path::absolute(config_dir.join(video)).map(tauri::Url::from_file_path) {
            Ok(Ok(file)) => file.into(),
            _ => return page, // no video: the page stays black
        }
    };
    // The screen saver ends at the first touch.
    let wake = if video == SCREENSAVER_VIDEO {
        "&wake"
    } else {
        ""
    };
    format!("{page}?video={}{wake}", url_encode(&address))
}

/// The page tells that somebody touched the screen saver. The touch itself never reaches the
/// site, which opens afterwards.
#[tauri::command]
fn wake(tx: tauri::State<mpsc::Sender<AppEvent>>) {
    let _ = tx.try_send(AppEvent::Touched);
}

/// Minimal query-string percent-encoding (P1-F1 Task 2: `safe.html`'s `?device=&err=`
/// params). No dependency pulls in a full `url`/`urlencoding` crate for two values —
/// unreserved chars (RFC 3986: alnum, `-`, `_`, `.`, `~`) pass through, everything else
/// (including `&`, `=`, `?`, newlines from a multi-line panic message) is `%XX`-encoded,
/// so the receiving page's `URLSearchParams` decodes it back exactly.
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod url_encode_tests {
    use super::url_encode;

    #[test]
    fn unreserved_chars_pass_through() {
        assert_eq!(url_encode("device-01_A.B~C"), "device-01_A.B~C");
    }

    #[test]
    fn reserved_and_control_chars_are_percent_encoded() {
        assert_eq!(url_encode("a b&c=d\n"), "a%20b%26c%3Dd%0A");
    }

    /// The 500-char cap the `--safe` path puts on `crash-panic.txt` before encoding
    /// before building its diagnostic URL. Guards the two ways that cap could break `safe.html`:
    /// a cut landing mid-UTF-8 (byte slicing would panic / emit an undecodable
    /// %-sequence — `.chars()` cannot), and unbounded 3x encode expansion.
    #[test]
    fn capped_error_text_stays_valid_utf8_and_bounded() {
        let huge: String = "パニック💥".repeat(10_000);
        let capped: String = huge.chars().take(500).collect();
        assert_eq!(capped.chars().count(), 500);
        // 3 bytes/char worst case, x3 for percent-encoding: comfortably under any
        // browser URL limit, which is the whole point of the cap.
        assert!(url_encode(&capped).len() <= 500 * 4 * 3);
        // Round-trips: every escape is a well-formed %XX of the original bytes.
        assert_eq!(url_encode(&capped).matches('%').count(), capped.len());
    }
}

#[cfg(test)]
mod offline_page_tests {
    const OFFLINE_HTML: &str = include_str!("../bundled/offline.html");

    #[cfg(target_os = "linux")]
    #[test]
    fn the_offline_page_gets_the_video_as_a_file_address() {
        assert_eq!(
            super::video_url(std::path::Path::new("/etc/my kiosk"), super::OFFLINE_VIDEO),
            "tauri://localhost/offline.html\
             ?video=file%3A%2F%2F%2Fetc%2Fmy%2520kiosk%2Fkiosk-offline.mp4"
        );
        assert_eq!(
            super::video_url(std::path::Path::new("/k"), super::SCREENSAVER_VIDEO),
            "tauri://localhost/offline.html\
             ?video=file%3A%2F%2F%2Fk%2Fkiosk-screensaver.mp4&wake"
        );
    }

    #[test]
    fn startup_empty_media_state_is_not_a_fatal_failure() {
        assert!(
            !OFFLINE_HTML.contains("fallback(\"emptied\""),
            "the offline page must not hide valid media during normal startup/reset"
        );
    }

    #[test]
    fn offline_video_uses_native_loop_without_hidden_buffer() {
        assert!(
            OFFLINE_HTML.contains("loop"),
            "the offline video must use the browser's native loop"
        );
        assert!(
            !OFFLINE_HTML.contains("offline-video-next"),
            "the offline page must not depend on a hidden second video"
        );
    }
}

/// Pure index-vs-count decision for `display.monitor` (spec §5.2): `requested`
/// is the configured index, `count` is `available_monitors().len()`. `Some`
/// is the in-range index to place the window on; `None` means fall back to
/// the primary monitor and emit `config.warn`. Split out from the Tauri
/// wiring in `setup` so this branch is host-testable without a real display.
fn resolve_monitor_index(requested: u32, count: usize) -> Option<usize> {
    let requested = requested as usize;
    (requested < count).then_some(requested)
}

#[cfg(test)]
mod monitor_index_tests {
    use super::resolve_monitor_index;

    #[test]
    fn in_range_index_is_kept() {
        assert_eq!(resolve_monitor_index(0, 2), Some(0));
        assert_eq!(resolve_monitor_index(1, 2), Some(1));
    }

    #[test]
    fn out_of_range_falls_back() {
        assert_eq!(resolve_monitor_index(5, 1), None);
    }

    #[test]
    fn index_equal_to_count_falls_back() {
        assert_eq!(resolve_monitor_index(1, 1), None);
    }

    #[test]
    fn zero_monitors_always_falls_back() {
        assert_eq!(resolve_monitor_index(0, 0), None);
    }
}

/// The install dir `kiosk.ini`/the credential file/the offline mp4 live in (spec §4):
/// next to the running exe, unless `--config <dir>` overrides it.
fn resolve_config_dir(override_dir: Option<&str>) -> PathBuf {
    match override_dir {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from(".")),
    }
}

/// The data dir (cache, spool, PIN lockout) — `%ProgramData%\kiosk\` on Windows,
/// `/var/lib/kiosk/` on Linux (spec §4). Never operator-overridden (unlike the install
/// dir): this is not something a `kiosk.ini` deployment ever needs to relocate.
///
/// The launcher's `resolve_data_dir` must return the identical path — it drains the
/// `spool/main` partition written here (P2-C C16).
#[cfg(windows)]
fn resolve_data_dir() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kiosk")
}

#[cfg(not(windows))]
fn resolve_data_dir() -> PathBuf {
    PathBuf::from("/var/lib/kiosk")
}

#[cfg(windows)]
fn machine_id() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let mut bytes = 0;
    // Safety: fixed registry paths; first call sizes the buffer, second writes only that size.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
        let mut value = vec![0u16; bytes as usize / 2];
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
        value.truncate(value.iter().position(|&c| c == 0).unwrap_or(value.len()));
        String::from_utf16(&value).ok()
    }
}

/// Pure, host-tested: the `/etc/machine-id` contents → a device id, or `None` when the
/// file is empty/whitespace. Split out of `machine_id` so the trimming rule is testable
/// without an `/etc` fixture.
#[cfg(not(windows))]
fn parse_machine_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// systemd's `/etc/machine-id` (spec §4). Absent or unreadable degrades exactly as the
/// Windows missing-MachineGuid path does — `None`, no panic, boot continues.
#[cfg(not(windows))]
fn machine_id() -> Option<String> {
    parse_machine_id(&std::fs::read_to_string("/etc/machine-id").ok()?)
}

#[cfg(all(test, not(windows)))]
mod data_dir_tests {
    use super::{parse_machine_id, resolve_data_dir};

    #[test]
    fn machine_id_is_trimmed() {
        assert_eq!(
            parse_machine_id("2c4a1b6e8f9d4c3b8a7e6f5d4c3b2a19\n"),
            Some("2c4a1b6e8f9d4c3b8a7e6f5d4c3b2a19".to_string())
        );
    }

    /// An empty or whitespace-only `/etc/machine-id` degrades exactly as the Windows
    /// no-MachineGuid path does: `None`, no panic, boot continues with the fallback id.
    #[test]
    fn an_empty_machine_id_file_degrades_to_none() {
        assert_eq!(parse_machine_id(""), None);
        assert_eq!(parse_machine_id("   \n"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_linux_data_dir_is_var_lib_kiosk() {
        assert_eq!(
            resolve_data_dir(),
            std::path::PathBuf::from("/var/lib/kiosk")
        );
    }
}

/// File-only breadcrumb, installed before telemetry exists (see call site in `main`).
/// Takes/chains the existing hook first (same discipline as `install_panic_hook`
/// below) so the stdlib default hook — which prints the panic message/backtrace to
/// stderr — is preserved rather than discarded; that stderr output is the only
/// panic diagnostics dev/debug console builds get.
/// `std::panic::take_hook`/`set_hook` compose: `install_panic_hook` below calls
/// `take_hook()` when it runs, which returns THIS closure and chains it as its
/// `default_hook`, so once telemetry comes up both the file write and `telem.panic`
/// fire on every panic — this one is never replaced, only wrapped.
fn install_panic_hook_file_only(data_dir: PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        write_crash_breadcrumb(&data_dir, info);
    }));
}

/// Best-effort durable breadcrumb for the launcher (P1-E) to attach to
/// watchdog.restart. No allocation-heavy / re-entrant work — a panic in
/// this hook must not cascade into a second panic. `File::create`
/// truncates: on a second panic (or a panic on another thread racing
/// this one) the file is silently overwritten, so it only ever holds
/// the MOST RECENT panic, not a history. That's fine for the launcher's
/// use case (attach the breadcrumb to the restart it's currently
/// handling) but means two panics in quick succession without an
/// intervening restart lose the first message.
fn write_crash_breadcrumb(data_dir: &Path, info: &std::panic::PanicHookInfo) {
    if let Ok(mut f) = std::fs::File::create(data_dir.join("crash-panic.txt")) {
        use std::io::Write;
        let _ = writeln!(f, "{info}"); // message + location
        let _ = f.sync_all();
    }
}

/// Best-effort crash telemetry (spec TEL-10, brief step 4).
///
/// The async `Logger` is owned by the logger thread (`telemetry::run`); a
/// `std::panic::set_hook` closure runs synchronously on the panicking thread and
/// cannot reach into that thread to call it directly. `Telemetry::panic` is the one
/// channel this closure CAN safely reach: `try_send` never blocks and never panics,
/// so installing this hook cannot itself become a second panic.
///
/// Durability is *mostly* already covered by the time this fires: `Logger::log`
/// fsyncs every WARNING+ entry synchronously as it is processed
/// (`kiosk_core::logging::spool::Spool::append`), so every event logged before the
/// crash (`net.offline`, `config.error`, …) is already durable on disk. The gap this
/// leaves is narrow: the crash entry itself is only enqueued, not yet fsynced, at the
/// moment this hook returns. In the common case — a panic inside one `tokio::spawn`ed
/// task, caught by that task's own unwind boundary — the process keeps running and the
/// still-alive logger thread drains and fsyncs it on its very next scheduling. The
/// entry is genuinely at risk only if the panic unwinds out of `main` itself (e.g. from
/// inside `.setup()`), tearing the whole runtime down before the logger thread gets that
/// next turn. Documented here rather than solved: a synchronous, reentrant-safe spool
/// write from inside a panic hook (racing the very same spool the logger thread also
/// holds open, violating the "one writer per segment" invariant — spec arch-01) would
/// be the "fragile mechanism" the brief warns against, not a fix.
fn install_panic_hook(telem: telemetry::Telemetry, data_dir: PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        telem.panic(&info.to_string());
        write_crash_breadcrumb(&data_dir, info);
    }));
}

/// How long a profile clear waits for the splash to replace the page on screen. Bounded: a
/// late clear is better than none.
const SPLASH_WAIT: Duration = Duration::from_secs(2);

/// Drives the FSM's effects into the live webview (spec §Architecture actor-spine).
/// The `Effect` → page decision itself is `effect::page_for` (pure, host-tested); this
/// only carries out what it decides.
#[derive(Clone)]
struct TauriSink {
    app: AppHandle,
    tx: mpsc::Sender<AppEvent>,
    telem: telemetry::Telemetry,
    /// Whether the splash is the page on screen, from the webview's page-load events.
    splash_on_screen: watch::Receiver<bool>,
    offline_url: String,
    screensaver_url: String,
}

impl TauriSink {
    fn navigate(&self, url: &str) {
        let Some(window) = self.app.get_webview_window(WINDOW_LABEL) else {
            eprintln!("TauriSink: window {WINDOW_LABEL:?} missing, cannot navigate to {url}");
            return;
        };
        match url.parse() {
            Ok(parsed) => {
                if let Err(e) = window.navigate(parsed) {
                    eprintln!("TauriSink: navigate({url}) failed: {e}");
                }
            }
            Err(e) => eprintln!("TauriSink: {url:?} is not a valid URL: {e}"),
        }
    }
}

impl EffectSink for TauriSink {
    fn dispatch(&mut self, effect: Effect) {
        if let Some(target) = effect::page_for(&effect) {
            match target {
                PageTarget::Remote(url) => self.navigate(&url),
                PageTarget::Offline => self.navigate(&self.offline_url),
                PageTarget::Screensaver => self.navigate(&self.screensaver_url),
                PageTarget::Splash => self.navigate(&bundled_url("splash.html")),
            }
            return;
        }
        match effect {
            // D2c: executes the real WebView2 clear (see `crate::clear`) and always
            // sends `AppEvent::ProfileCleared` back, releasing the P1-D1 `Clearing`
            // privacy gate — on the success path AND on any cast/call failure (never
            // strand the kiosk on the gate). `full` has no partial-clear counterpart in
            // the FSM (rule 9 only ever emits `{full: true}`), so it is intentionally
            // unused here rather than threaded into a data-kind choice that has no
            // caller.
            Effect::ClearProfile { full: _ } => {
                let Some(window) = self.app.get_webview_window(WINDOW_LABEL) else {
                    eprintln!("TauriSink: window {WINDOW_LABEL:?} missing, cannot clear profile");
                    // Never strand the Clearing gate even when the window is gone.
                    let _ = self.tx.try_send(AppEvent::ProfileCleared);
                    return;
                };
                // The FSM sends `ShowSplash` right before this effect. Clear only once the
                // splash has replaced the old page, which could write its data back.
                let mut splash = self.splash_on_screen.clone();
                let (tx, telem) = (self.tx.clone(), self.telem.clone());
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(SPLASH_WAIT, splash.wait_for(|on| *on)).await;
                    clear::clear(&window, tx, telem);
                });
            }
            other => {
                unreachable!("effect::page_for only returns None for ClearProfile, got {other:?}")
            }
        }
    }
}

#[tokio::main]
async fn main() {
    // P1-D2e Task 2: process-start instant for `health.sample`'s `uptime_secs` —
    // taken as early as possible so uptime reflects the whole process lifetime,
    // not just the time since the health task was spawned.
    let process_started = Instant::now();
    let args = cli::Args::parse(std::env::args());
    let config_dir = resolve_config_dir(args.config.as_deref());

    // `data_dir` is pure/CLI-independent (spec §4), so resolve it before config load.
    let data_dir = resolve_data_dir();
    // Best-effort: %ProgramData%\kiosk\ isn't created until spool.rs runs
    // later, both after the two early panic sites below. Without this, File::create
    // in the hook fails silently on a fresh install and there's no breadcrumb at all.
    let _ = std::fs::create_dir_all(&data_dir);
    install_panic_hook_file_only(data_dir.clone());

    let ini_path = config_dir.join("kiosk.ini");
    let machine_id = machine_id();
    let (booted, config_error) = boot::load(&ini_path, machine_id.as_deref());
    let safe = args.safe || config_error.is_some();
    // Config faults win over an older crash breadcrumb. Missing breadcrumb degrades to
    // "unknown"; neither case can abort the safe renderer.
    let safe_error = config_error.clone().or_else(|| {
        args.safe.then(|| {
            std::fs::read_to_string(data_dir.join("crash-panic.txt"))
                .unwrap_or_else(|_| "unknown".to_string())
        })
    });

    // The settings are read once, here: a change takes effect at the next start.
    let bootstrap = booted.manager.bootstrap().clone();
    let ready = selfwatch::Ready::default();
    selfwatch::spawn(
        ready.clone(),
        Duration::from_secs(bootstrap.startup_grace_s),
        args.safe,
    );
    let device_id = booted.manager.device_id().to_string();
    // Build once, before `device_id` moves into telemetry. Recovery uses this same
    // diagnostic URL, never the configured remote home, while safe mode is active.
    let safe_url = safe.then(|| {
        // Cap before encoding: percent expansion cannot create an unusably long URL.
        let error: String = safe_error
            .as_deref()
            .unwrap_or("unknown")
            .chars()
            .take(500)
            .collect();
        format!(
            "{}?device={}&err={}",
            bundled_url("safe.html"),
            url_encode(&device_id),
            url_encode(&error),
        )
    });
    let revision = booted.manager.revision();
    let home_url = safe_url
        .clone()
        .unwrap_or_else(|| booted.manager.home_url());
    let network = booted.manager.current().network.clone();
    let display = booted.manager.current().display.clone();
    let content_zoom = booted.manager.current().content.zoom;
    let idle_reset_seconds = booted.manager.current().content.idle_reset_seconds;
    let allow_text_selection = booted.manager.current().input.allow_text_selection;
    let nightly_reload = booted.manager.current().maintenance.nightly_reload.clone();
    let restart_app = booted.manager.current().maintenance.restart_app.clone();
    let maintenance_timezone = booted.manager.current().maintenance.timezone.clone();
    let health_sample_s = booted.manager.current().logging.health_sample_s;
    let max_webview_mem_mb = booted.manager.current().maintenance.max_webview_mem_mb;
    let logging = booted.manager.current().logging.clone();
    let logging_level = logging.level.clone();
    // `input.exit_gesture` wins over `kiosk.ini`'s `[exit_gesture]` (cfg-12). Both trigger
    // paths get the result: `shortcuts::install`'s chord and `gesture::install`'s taps.
    let exit_gesture = gesture::effective_gesture(
        booted.manager.current().input.exit_gesture.as_ref(),
        bootstrap.exit_gesture.as_ref(),
    );
    let exit_pin = exit_gesture.as_ref().map(|g| g.pin_hash.clone());
    let account = ServiceAccount::load(
        &bootstrap,
        &config_dir,
        credential_acl::credential_is_owner_only,
    );
    let probe_url = resolve_probe_url(&network.connectivity_check_url, &home_url);
    let machine_cfg = booted.machine_cfg;
    let first_event = booted.first_event;
    let warnings = booted.warnings;

    // Built before the window, so the very first navigation is already judged by it.
    let policy = if safe {
        NavPolicy::from_config(&kiosk_core::config::schema::Content::default(), &home_url)
    } else {
        NavPolicy::from_config(&booted.manager.current().content, &home_url)
    };
    let nav_policy: SharedNavPolicy = Arc::new(policy);

    // TEL-01: ONE clock, cloned into both the logger stack and the prober. Two
    // independent clocks would give each its own, disagreeing view of the
    // Date-header bootstrap.
    let clock = TrustedClock::new();

    let (tx, rx) = event_channel(first_event);
    let cancel = CancellationToken::new();
    let prober = Prober::new(clock.clone());
    // The P1-B logger `Transport` is `reqwest::blocking`, which panics if it is built
    // OR driven inside a tokio runtime (it stands up and drops its own internal
    // runtime, forbidden in an async context). So the ENTIRE logger stack — `build`
    // (which constructs the blocking client) and the drain loop `run` — lives on a
    // DEDICATED OS THREAD, off this `#[tokio::main]` runtime, talking over a
    // `std::sync::mpsc` channel. The thread hands the `Telemetry` handle back for the
    // async tasks to clone.
    //
    // A setup fault degrades to `Telemetry::disabled()` without replacing the visible page.
    let app_version = kiosk_core::app_version().to_string();
    let cancel_log = cancel.clone();
    // Published by `telemetry::run` on the logger thread, read by `health::run`
    // (spawned below) — see `telemetry::run`'s doc comment for why this atomic,
    // rather than a direct cross-thread `Logger::dropped_expired()` call, is the
    // plumbing: the `Logger` lives on this dedicated OS thread and is never `Sync`
    // across it.
    let dropped_expired = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let dropped_expired_log = dropped_expired.clone();
    let (handle_tx, handle_rx) = std::sync::mpsc::channel::<Option<telemetry::Telemetry>>();
    let panic_hook_data_dir = data_dir.clone();
    let telemetry_data_dir = data_dir.clone();
    let key_problem = account.as_ref().err().cloned();
    let account = account.unwrap_or(None);
    let spawned = std::thread::Builder::new()
        .name("telemetry".into())
        .spawn(move || {
            match telemetry::build(
                &bootstrap,
                account,
                &device_id,
                clock,
                app_version,
                revision,
                &telemetry_data_dir,
                &logging,
            ) {
                Ok((telem, logger, log_rx)) => {
                    let _ = handle_tx.send(Some(telem));
                    telemetry::run(logger, log_rx, cancel_log, dropped_expired_log);
                }
                Err(e) => {
                    eprintln!("kiosk-main: telemetry disabled ({e}); continuing without it");
                    let _ = handle_tx.send(None);
                }
            }
        });
    // A thread-spawn failure must not black-screen the kiosk either: the moved
    // `handle_tx` drops with the un-spawned closure, so `handle_rx.recv()` below fails
    // through to `Telemetry::disabled()`. Same degrade as a build failure.
    if let Err(e) = spawned {
        eprintln!("kiosk-main: telemetry thread spawn failed ({e}); continuing without it");
    }
    let telem = handle_rx
        .recv()
        .ok()
        .flatten()
        .unwrap_or_else(telemetry::Telemetry::disabled);
    telem.set_level(&logging_level);

    install_panic_hook(telem.clone(), panic_hook_data_dir);
    telem.app_start();
    telem.config_applied(revision, &warnings);
    if let Some(error) = &config_error {
        telem.config_error(error);
    }
    if let Some(reason) = &key_problem {
        telem.config_warn("kiosk.credential", reason);
    }

    // `--safe` must make no remote request: no prober and no site.
    if !safe {
        tokio::spawn(retry::run(
            home_url,
            retry::EVERY,
            tx.clone(),
            cancel.clone(),
        ));
        tokio::spawn(probe::run(
            prober,
            network,
            probe_url,
            tx.clone(),
            telem.clone(),
            cancel.clone(),
        ));
    }
    // P1-D2c Task 3: emits `IdleExpired` UNCONDITIONALLY — the FSM (rule 9) already
    // no-ops it outside `Online`, so no state check belongs here too.
    let screensaver_seconds = match display.screensaver_seconds {
        0 => 0,
        _ if !config_dir.join(SCREENSAVER_VIDEO).is_file() => {
            telem.config_warn(
                "display.screensaver_seconds",
                &format!("no {SCREENSAVER_VIDEO} next to kiosk.ini; no screen saver"),
            );
            0
        }
        seconds => seconds,
    };
    tokio::spawn(idle::run(
        idle_reset_seconds,
        screensaver_seconds,
        tx.clone(),
        cancel.clone(),
    ));

    // P1-D2e Task 2: periodic `health.sample`. `resolve_data_dir()` is a pure
    // function of `%ProgramData%`, cheap to call again here — the `data_dir` bound
    // at the top of `main` was already moved into the telemetry thread's closure
    // above (same pattern as `pinpad_state` below).
    // sysinfo's process refresh can otherwise retain one /proc/stat handle per
    // tracked process. Disable that cache before the health task's first refresh.
    sysinfo::set_open_files_limit(0);
    tokio::spawn(health::run(
        System::new(),
        Disks::new_with_refreshed_list(),
        resolve_data_dir(),
        process_started,
        health_sample_s,
        Arc::new(move || dropped_expired.load(std::sync::atomic::Ordering::Relaxed)),
        telem.clone(),
        cancel.clone(),
        max_webview_mem_mb,
    ));

    // Keep-awake (spec §7, display.keep_awake): asserted once at startup, for the
    // life of the process — WebView2/tao has no per-window "don't sleep" flag, so
    // this is the process-wide Win32 mechanism instead. `ES_CONTINUOUS` makes the
    // state persist until explicitly cleared or the process exits; there is no
    // matching "undo" call because the kiosk process is expected to hold this for
    // its entire lifetime (Windows itself resets a thread's execution state to
    // `ES_CONTINUOUS`-off when the thread exits).
    #[cfg(windows)]
    if display.keep_awake {
        use windows::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        };
        // Safety: `SetThreadExecutionState` is a plain Win32 call with no invariants
        // beyond a valid flags value, which the three constants above are.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }

    // Linux defense-in-depth: the packaged image masks the sleep targets and
    // keeps logind idle actions disabled, so this inhibitor is not the primary
    // keep-awake control. It remains useful if an operator unmasks a target.
    #[cfg(target_os = "linux")]
    if display.keep_awake {
        match std::process::Command::new("systemd-inhibit")
            .args([
                "--what=idle:sleep",
                "--who=kiosk-browser",
                "--why=kiosk display",
                "--mode=block",
                "cat",
            ])
            .stdin(std::process::Stdio::piped())
            .spawn()
        {
            Ok(mut child) => {
                // Keeping this pipe open is the inhibitor. Taking and dropping it
                // immediately would make `cat` see EOF and release the lock.
                let inhibit_pipe = child.stdin.take();
                let telem_inhibit = telem.clone();
                std::thread::spawn(move || {
                    let _inhibit_pipe = inhibit_pipe;
                    let status = child.wait();
                    telem_inhibit.config_warn(
                        "display.keep_awake",
                        &format!("inhibitor exited: {status:?}"),
                    );
                });
            }
            Err(e) => telem.config_warn(
                "display.keep_awake",
                &format!("systemd-inhibit spawn failed: {e}"),
            ),
        }
    }

    let windowed = args.windowed;
    let tx_setup = tx.clone();
    let offline_url = video_url(&config_dir, OFFLINE_VIDEO);
    let screensaver_url = video_url(&config_dir, SCREENSAVER_VIDEO);
    let telem_setup = telem.clone();
    let cancel_setup = cancel.clone();
    let nav_policy_setup = nav_policy.clone();
    let exit_gesture_setup = exit_gesture.clone();
    let ready_setup = ready.clone();
    let data_dir_setup = data_dir.clone();

    // P1-D2c Task 5: the `verify_pin` command's state. `resolve_data_dir()` is a
    // pure function of `%ProgramData%`, cheap to call again here — the `data_dir`
    // bound at the top of `main` was already moved into the telemetry thread's
    // closure above. `PinPadState::new` seeds the authoritative in-memory lockout
    // from disk once, here at startup.
    let pinpad_state = pinpad::PinPadState::new(exit_pin, resolve_data_dir());

    tauri::Builder::default()
        .manage(pinpad_state)
        .manage(telem.clone())
        .manage(tx.clone())
        .invoke_handler(tauri::generate_handler![
            pinpad::verify_pin,
            media::media_error,
            wake
        ])
        // Serve the two videos (spec §3.4: they sit next to `kiosk.ini` and can be replaced) to
        // the bundled offline.html at a fixed origin. A custom scheme rather than the built-in
        // asset protocol because the latter's `scope` is static config and cannot cleanly cover
        // a runtime install dir. Linux does not use this: see `video_url`.
        .register_uri_scheme_protocol("kioskasset", move |_ctx, req| {
            let video = match req.uri().path().trim_start_matches('/') {
                SCREENSAVER_VIDEO => SCREENSAVER_VIDEO,
                _ => OFFLINE_VIDEO,
            };
            let range = req.headers().get(tauri::http::header::RANGE);
            media::video(&config_dir.join(video), range.and_then(|r| r.to_str().ok()))
        })
        .setup(move |app| {
            let mut builder = tauri::WebviewWindowBuilder::new(
                app,
                WINDOW_LABEL,
                tauri::WebviewUrl::App("splash.html".into()),
            );
            // Built hidden, shown after `display.monitor` placement below. Two reasons,
            // both load-bearing:
            //   1. No flash — without this the window would be visible at its default
            //      size/position for the moment between `build()` and the fullscreen
            //      call, which on a kiosk is an ugly boot artifact.
            //   2. `fullscreen(true)` is NOT set on the builder (it used to be). A
            //      window that is already fullscreen when `set_position` runs keeps the
            //      size it captured from whatever monitor it was born on: the
            //      2026-07-28 smoke measured 1920x1200 (the 125%-scaled primary's
            //      physical extent) on a 1920x1080 external panel — the move worked, the
            //      size did not follow. `set_fullscreen(true)` AFTER `set_position`
            //      re-evaluates the monitor the window is currently on, so it sizes to
            //      the target. Order is: build hidden → position → fullscreen → show.
            builder = builder.visible(false);
            builder = if windowed {
                builder.inner_size(1280.0, 800.0).decorations(true)
            } else {
                builder.decorations(false).always_on_top(true).focused(true)
            };
            // P1-D2b Task 6: the ONE `initialization_script` call for this webview
            // (a second call elsewhere would clobber this one — see `inject`'s module
            // doc on why this is build-time-only, next-restart to change).
            builder = builder.initialization_script(inject::build_injection(
                display.cursor_autohide_seconds,
                allow_text_selection,
                cfg!(windows),
            ));

            // `Started` is reported once the new page has replaced the old one (WebKit's
            // `Committed`, WebView2's `ContentLoading`), which is what the clear waits for.
            let (splash_tx, splash_on_screen) = watch::channel(false);
            let splash_url = bundled_url("splash.html");
            builder = builder.on_page_load(move |_window, page| {
                if page.event() == tauri::webview::PageLoadEvent::Started {
                    splash_tx.send_replace(page.url().as_str() == splash_url);
                }
            });

            // Linux nav guard (P2-A): wry already installs the `decide-policy` handler this drives
            // (`wry-0.55.1/src/webkitgtk/mod.rs:547-576`) — NavigationAction only, every frame,
            // correct return value. Do NOT hand-write a `decide-policy` handler.
            //
            // `nav::ENFORCE_ALL_FRAMES` (always `true`) is a deliberate Linux decision —
            // enforce on ALL frames — not a transfer of the Windows justification. A blocked
            // sub-frame therefore reports `nav.blocked{reason: "not_allowlisted"}` where
            // Windows reports `"egress"`.
            #[cfg(not(windows))]
            {
                let guard_policy = nav_policy_setup.clone();
                let guard_telem = telem_setup.clone();
                builder = builder.on_navigation(move |url| {
                    let decision = scheme_guard::navigation_block_reason(
                        url.as_str(),
                        guard_policy.scheme_allowlist(),
                    )
                    .or_else(|| {
                        nav::should_block(&guard_policy, url.as_str(), nav::ENFORCE_ALL_FRAMES)
                    });
                    match decision {
                        Some(reason) => {
                            guard_telem.nav_blocked(reason.as_str(), url.as_str());
                            false
                        }
                        None => true,
                    }
                });
                // §7: "new windows navigate in place". Hand the URL back to the main webview and
                // THEN deny: `navigate` is a dispatcher-proxied non-blocking send, safe from the
                // event-loop thread, and the resulting load re-enters `on_navigation` above and
                // faces the same guard — exactly Windows' `SetHandled(true)` + `Navigate`. Deny
                // explicitly rather than relying on wry not connecting `connect_create`.
                let popup_handle = app.handle().clone();
                builder = builder.on_new_window(move |url, _features| {
                    // Not our own pages: WebKit keeps the site out of them, but this load would
                    // count as the app's, and offline.html opens any file it is given.
                    if url.scheme() != "tauri" {
                        if let Some(w) = popup_handle.get_webview_window(WINDOW_LABEL) {
                            let _ = w.navigate(url);
                        }
                    }
                    tauri::webview::NewWindowResponse::Deny
                });

                let dl_telem = telem_setup.clone();
                builder = builder.on_download(move |_webview, event| match event {
                    tauri::webview::DownloadEvent::Requested { url, .. } => {
                        dl_telem.nav_blocked(scheme_guard::REASON_DOWNLOAD, url.as_str());
                        false
                    }
                    _ => true,
                });
            }

            let window = builder.build()?;

            // display.monitor (spec §5.2): an out-of-range index must never
            // leave the kiosk without a window or panic at startup — a
            // failed monitor query or a bad config index both fall back to
            // the primary monitor. `available_monitors`/`primary_monitor`
            // return `Result`/`Option`, so every failure path below is
            // `Ok`/`Some`-checked, never `unwrap`ed.
            if let Ok(monitors) = window.available_monitors() {
                let target = resolve_monitor_index(display.monitor, monitors.len())
                    .and_then(|i| monitors.get(i));
                match target {
                    Some(m) => {
                        let _ = window.set_position(*m.position());
                    }
                    None => {
                        telem_setup.config_warn(
                            "display.monitor",
                            "index beyond available displays; using primary",
                        );
                        if let Ok(Some(primary)) = window.primary_monitor() {
                            let _ = window.set_position(*primary.position());
                        }
                        // No primary monitor resolvable either: leave the window
                        // wherever Tauri's own default placement put it rather
                        // than failing startup.
                    }
                }
            }

            // AFTER positioning — see the builder comment above. Unconditional (not
            // inside the `available_monitors` block) so a failed monitor query still
            // yields a fullscreen kiosk on whatever monitor Tauri picked, rather than a
            // small floating window.
            if !windowed {
                // cage 0.2 (Ubuntu 26.04) crashes if a window asks for full screen before it is
                // on the screen.
                if cfg!(target_os = "linux") {
                    let _ = window.show();
                }
                let _ = window.set_fullscreen(true);
            }
            let _ = window.show();
            let _ = window.set_focus();

            nav::install(
                &window,
                tx_setup.clone(),
                telem_setup.clone(),
                nav_policy_setup.clone(),
                ready_setup.clone(),
            );
            scheme_guard::install(&window, telem_setup.clone(), nav_policy_setup.clone());
            egress::install(
                &window,
                telem_setup.clone(),
                nav_policy_setup.clone(),
                data_dir_setup,
            );
            hardening::apply(
                &window,
                nav_policy_setup.clone(),
                content_zoom,
                telem_setup.clone(),
            );
            shortcuts::install(&window, app.handle().clone(), exit_gesture_setup.clone());
            gesture::install(&window, app.handle().clone(), exit_gesture_setup.clone());
            recovery::install(
                &window,
                tx_setup.clone(),
                telem_setup.clone(),
                nav_policy_setup.clone(),
            );

            // focus.lost (spec §7): best-effort, not a security boundary — a kiosk
            // that gets alt-tabbed away logs it (spec taxonomy `focus.lost`, WARNING)
            // and immediately asks the window manager to give it the foreground back.
            // `set_focus` here can itself lose again (e.g. a genuinely modal system
            // dialog); that just re-fires this same handler, which tries again on the
            // next loss — no special-casing needed.
            let window_focus = window.clone();
            let telem_focus = telem_setup.clone();
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::Focused(false) = event {
                    telem_focus.focus_lost();
                    if let Err(e) = window_focus.set_focus() {
                        eprintln!("kiosk-main: set_focus (focus.lost reassert) failed: {e}");
                    }
                }
            });

            let sink = TauriSink {
                app: app.handle().clone(),
                tx: tx_setup.clone(),
                telem: telem_setup.clone(),
                splash_on_screen,
                offline_url,
                screensaver_url,
            };
            // P1-F1 Task 2: `--safe` never drives the FSM (`AppState::Safe` has no
            // `Event` transitions in) or spawns the remote-content driver — it just
            // renders the bundled safe page once, directly, with the device id plus
            // config fault or last crash breadcrumb. Missing detail degrades to
            // "unknown", never a panic or blank screen.
            if let Some(safe_url) = safe_url.as_deref() {
                sink.navigate(safe_url);
            } else {
                // P1-F1 Task 3: nightly-reload timer. Fires `IdleExpired` INTO the FSM
                // rather than navigating the webview directly, so the reload obeys the
                // machine's rules (state.rs rule 9): Online + idle_clear clears the
                // profile first and re-navigates only after `ProfileCleared` (the
                // privacy gate), Online without idle_clear reloads home, and any other
                // state shows nothing new (Offline only remembers the clear) —
                // a 04:00 reload must not replace the offline video with a doomed remote
                // load, nor paint home over an in-progress clear. `--safe` never spawns this (same
                // `if safe {} else {}` split as the FSM driver above).
                let tx_reload = tx_setup.clone();
                let maint_telem = telem_setup.clone();
                tokio::spawn(maintenance::run(
                    nightly_reload,
                    maintenance_timezone.clone(),
                    move || {
                        let _ = tx_reload.try_send(AppEvent::IdleExpired);
                    },
                    move || {
                        maint_telem.config_warn(
                            "maintenance.nightly_reload",
                            "unparseable HH:MM or unknown timezone; nightly reload disabled",
                        )
                    },
                    cancel_setup.clone(),
                ));

                let restart_telem = telem_setup.clone();
                tokio::spawn(maintenance::run(
                    restart_app,
                    maintenance_timezone,
                    || selfwatch::end_process(0),
                    move || {
                        restart_telem.config_warn(
                            "maintenance.restart_app",
                            "unparseable HH:MM or unknown timezone; scheduled restart disabled",
                        )
                    },
                    cancel_setup.clone(),
                ));

                tokio::spawn(driver::run(
                    rx,
                    Driver {
                        machine: Machine::new(machine_cfg),
                    },
                    Box::new(sink),
                    cancel_setup.clone(),
                ));
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("kiosk-main: failed to start")
        // The graceful-exit path: on a locked-down kiosk tao usually tears the process
        // down without ever reaching here, so this is best-effort only — WARNING+
        // durability already rests on `Spool::append`'s synchronous fsync (see
        // `install_panic_hook`), not on this `app.stop`.
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                telem.app_stop();
                cancel.cancel();
                // Time for the logger thread to write that. Tauri would now exit normally,
                // which can hang on Windows with the self-check already gone.
                std::thread::sleep(Duration::from_millis(500));
                selfwatch::end_process(0);
            }
        });
}
