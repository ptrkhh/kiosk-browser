//! What the Android app shares with the desktop app: settings, connection check, idle timers,
//! navigation rules, staff PIN and logs. The Kotlin side owns the screen: it gets commands
//! ([`Screen`]) and reports back with [`Kiosk::event`]. [`jni_api`] is the bridge.

mod jni_api;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiosk_core::app::state::{Effect, Event as AppEvent, Machine};
use kiosk_core::config::schema::{Content, Permissions};
use kiosk_core::logging::auth::ServiceAccount;
use kiosk_core::logging::time::TrustedClock;
use kiosk_core::nav::BlockReason;
use kiosk_core::net::prober::Prober;
use kiosk_core::net::reach::resolve_probe_url;
use kiosk_core::watchdog::{CRASH_LIMIT, SAFE_RETRY_S, WINDOW_S};
use kiosk_runtime::driver::{self, Driver, EffectSink};
use kiosk_runtime::gesture::{
    effective_gesture, in_region, EffectiveGesture, TapCounter, TAP_WINDOW_MS,
};
use kiosk_runtime::nav_policy::NavPolicy;
use kiosk_runtime::pinpad::{now_unix, PinPadState, PinResult};
use kiosk_runtime::telemetry::{self, Telemetry};
use kiosk_runtime::{boot, health, idle, maintenance, probe, retry};
use serde::Serialize;
use sysinfo::{Disks, System};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Called with what to show: `site` (and its address), `offline`, `screensaver`, `blank`;
/// or what to do: `clear` (delete the visitor's data, then report `cleared`), `restart`.
pub type Screen = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// What the screen needs to know at the start.
#[derive(Debug, Serialize)]
pub struct View {
    pub device_id: String,
    /// Shown instead of the site.
    pub error: Option<String>,
    pub zoom: f64,
    pub keep_awake: bool,
    /// `content.clear_data_on_reset`.
    pub clear_data: bool,
    pub permissions: Permissions,
}

pub struct Kiosk {
    policy: NavPolicy,
    telem: Telemetry,
    pin: PinPadState,
    taps: Mutex<Option<(TapCounter, EffectiveGesture)>>,
    idle_reset: bool,
    tx: mpsc::Sender<AppEvent>,
    cancel: CancellationToken,
    _runtime: tokio::runtime::Runtime,
}

impl Kiosk {
    /// `settings`: the folder with `kiosk.ini` and `kiosk-config.json`. `data`: for the logs and
    /// the PIN's lockout. `device_id` is used when `kiosk.ini` has none.
    pub fn start(settings: &Path, data: &Path, device_id: &str, screen: Screen) -> (Kiosk, View) {
        let started = Instant::now();
        let (booted, config_error) = boot::load(&settings.join("kiosk.ini"), Some(device_id));
        let crashes = crash_loop(data, now_unix());
        let error = config_error.clone().or_else(|| {
            crashes.then(|| "The kiosk stopped several times in a short time.".to_string())
        });
        let config = booted.manager.current().clone();
        let bootstrap = booted.manager.bootstrap();

        let clock = TrustedClock::new();
        let cancel = CancellationToken::new();
        let account = ServiceAccount::load(bootstrap, settings, only_ours);
        let key_problem = account.as_ref().err().cloned();
        let (telem, dropped_expired, _logger) = telemetry::spawn(
            &booted.manager,
            account.unwrap_or(None),
            clock.clone(),
            data,
            cancel.clone(),
        );
        let panic_telem = telem.clone();
        std::panic::set_hook(Box::new(move |info| panic_telem.panic(&info.to_string())));
        telem.app_start();
        telem.config_applied(booted.manager.revision(), &booted.warnings);
        if let Some(error) = &config_error {
            telem.config_error(error);
        }
        if let Some(reason) = &key_problem {
            telem.config_warn("kiosk.credential", reason);
        }

        let home = booted.manager.home_url();
        let content = match error {
            Some(_) => Content::default(),
            None => config.content.clone(),
        };
        let gesture = effective_gesture(
            config.input.exit_gesture.as_ref(),
            bootstrap.exit_gesture.as_ref(),
        );
        let pin_hash = gesture.as_ref().map(|g| g.pin_hash.clone());
        let (tx, rx) = mpsc::channel(64);
        let _ = tx.try_send(booted.first_event);

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the runtime starts");
        let in_runtime = runtime.enter();
        sysinfo::set_open_files_limit(0);
        // shortcut: no memory limit, an app cannot see the web view's memory on Android; the
        // system ends the web view when memory runs out, and the app opens the site again.
        tokio::spawn(health::run(
            System::new(),
            Disks::new_with_refreshed_list(),
            data.to_path_buf(),
            started,
            config.logging.health_sample_s,
            Arc::new(move || dropped_expired.load(std::sync::atomic::Ordering::Relaxed)),
            telem.clone(),
            cancel.clone(),
            0,
            || {},
        ));
        if error.is_none() {
            let probe_url = resolve_probe_url(&config.network.connectivity_check_url, &home);
            tokio::spawn(retry::run(
                home.clone(),
                retry::EVERY,
                tx.clone(),
                cancel.clone(),
            ));
            tokio::spawn(probe::run(
                Prober::new(clock),
                config.network.clone(),
                probe_url,
                tx.clone(),
                telem.clone(),
                cancel.clone(),
            ));
            idle::note_activity();
            tokio::spawn(idle::run(
                config.content.idle_reset_seconds,
                config.display.screensaver_seconds,
                idle::idle_secs,
                tx.clone(),
                cancel.clone(),
            ));
            let daily = |time: Option<String>, field: &'static str, act: Box<dyn Fn() + Send>| {
                let telem = telem.clone();
                tokio::spawn(maintenance::run(
                    time,
                    config.maintenance.timezone.clone(),
                    act,
                    move || telem.config_warn(field, "unknown time or timezone; turned off"),
                    cancel.clone(),
                ));
            };
            let reload = tx.clone();
            daily(
                config.maintenance.nightly_reload.clone(),
                "maintenance.nightly_reload",
                Box::new(move || {
                    let _ = reload.try_send(AppEvent::IdleExpired);
                }),
            );
            let restart = screen.clone();
            daily(
                config.maintenance.restart_app.clone(),
                "maintenance.restart_app",
                Box::new(move || restart("restart", "")),
            );
            let machine = Machine::new(booted.machine_cfg);
            tokio::spawn(driver::run(
                rx,
                Driver { machine },
                Box::new(Sink(screen)),
                cancel.clone(),
            ));
        } else if config_error.is_none() {
            let starts = data.join(STARTS_FILE);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(SAFE_RETRY_S)).await;
                let _ = std::fs::remove_file(starts);
                screen("restart", "");
            });
        }
        drop(in_runtime);

        let kiosk = Kiosk {
            policy: NavPolicy::from_config(&content, &home),
            telem,
            pin: PinPadState::new(pin_hash, data.to_path_buf()),
            taps: Mutex::new(gesture.map(|g| (TapCounter::new(g.taps, TAP_WINDOW_MS), g))),
            idle_reset: config.content.idle_reset_seconds > 0,
            tx,
            cancel,
            _runtime: runtime,
        };
        let view = View {
            device_id: booted.manager.device_id().to_string(),
            error,
            zoom: config.content.zoom,
            keep_awake: config.display.keep_awake,
            clear_data: content.clear_data_on_reset,
            permissions: content.permissions,
        };
        (kiosk, view)
    }

    /// `failed`: the site did not load. `cleared`: the visitor's data is deleted. `touched`: a
    /// touch ended the screen saver. `shown`: the site is on the screen. `slept`: the screen went
    /// off, and the idle timer stands still until it is on again.
    pub fn event(&self, name: &str) {
        let event = match name {
            "failed" => AppEvent::NavigationFailed,
            "cleared" => AppEvent::ProfileCleared,
            "touched" => AppEvent::Touched,
            "shown" => AppEvent::SiteShown,
            "slept" if self.idle_reset => AppEvent::IdleExpired,
            "slept" => return,
            _ => return debug_assert!(false, "unknown event {name}"),
        };
        let _ = self.tx.try_send(event);
    }

    /// Whether the site may open (`main_frame`) or load `url`. A refusal is logged.
    pub fn allowed(&self, url: &str, main_frame: bool) -> bool {
        let refused = if !main_frame {
            (!self.policy.resource_allowed(url)).then_some("egress")
        } else if !url.starts_with("http") {
            // No other app may come up, so `content.scheme_allowlist` does nothing here.
            Some(BlockReason::SchemeNotAllowed.as_str())
        } else {
            let decision = self.policy.decision_for(url);
            decision.block_reason().map(BlockReason::as_str)
        };
        if let Some(reason) = refused {
            self.telem.nav_blocked(reason, url);
        }
        refused.is_none()
    }

    /// Somebody touched the screen. True: it was the last of the staff's taps, ask for the PIN.
    pub fn tap(&self, x: f64, y: f64, width: f64, height: f64) -> bool {
        idle::note_activity();
        let mut taps = self.taps.lock().unwrap_or_else(|e| e.into_inner());
        let Some((counter, gesture)) = taps.as_mut() else {
            return false;
        };
        in_region(x, y, width, height, gesture.region) && counter.tap(now_unix_ms())
    }

    pub fn verify_pin(&self, pin: &str) -> PinResult {
        self.pin.attempt(pin, now_unix())
    }

    /// `crash`: the web view died or hung. `error`: the site did not load. `panic`: the app
    /// itself. `warn`: anything else.
    pub fn log(&self, kind: &str, detail: &str) {
        match kind {
            "crash" => self.telem.webview_crash(detail),
            "error" => self.telem.nav_error(detail),
            "panic" => self.telem.panic(detail),
            _ => self.telem.config_warn("android", detail),
        }
    }

    /// Before the process ends: writes the last log lines.
    pub fn stop(&self) {
        self.telem.app_stop();
        self.cancel.cancel();
        std::thread::sleep(Duration::from_millis(500));
    }
}

struct Sink(Screen);

impl EffectSink for Sink {
    fn dispatch(&mut self, effect: Effect) {
        match effect {
            Effect::Navigate(url) => (self.0)("site", &url),
            Effect::ShowVideo => (self.0)("offline", ""),
            Effect::ShowScreensaver => (self.0)("screensaver", ""),
            Effect::ShowSplash => (self.0)("blank", ""),
            Effect::ClearProfile { full: _ } => (self.0)("clear", ""),
        }
    }
}

const STARTS_FILE: &str = "starts.json";

/// Android starts the home app again after a crash. Notes this start, and tells whether there
/// were too many lately.
fn crash_loop(data: &Path, now: i64) -> bool {
    let path = data.join(STARTS_FILE);
    let mut starts: Vec<i64> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    starts.retain(|&t| t <= now && now - t <= WINDOW_S as i64);
    starts.push(now);
    let _ = std::fs::write(&path, serde_json::json!(starts).to_string());
    starts.len() > CRASH_LIMIT
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The settings folder is private to the app, unless something is very wrong.
#[cfg(unix)]
fn only_ours(path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o077 == 0)
}
#[cfg(not(unix))]
fn only_ours(_path: &Path) -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests;
