//! kiosk-launcher — the supervisor (spec §3.1): keeps `kiosk-main` running. This file only
//! puts the parts together; the work is in the crate's lib target (`lib.rs`).

// Release builds open no console window, same as kiosk-main: double-clicking the exe
// would otherwise leave a console behind the kiosk, and closing it kills the kiosk.
#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

use kiosk_launcher::{job, supervisor};

use kiosk_core::config::bootstrap::BootstrapConfig;
use kiosk_core::watchdog::Watchdog;
use std::path::{Path, PathBuf};

/// The install dir `kiosk.ini` and the credential live in (spec §4): next to the
/// running exe, unless `--config <dir>` overrides it. Same convention and same
/// flag as kiosk-main's `cli`/`resolve_config_dir`, so both processes read the
/// same files — and the supervisor passes this directory to the child as its
/// own `--config`.
fn resolve_config_dir(args: impl Iterator<Item = String>) -> PathBuf {
    let mut args = args.skip(1);
    let mut override_dir = None;
    while let Some(a) = args.next() {
        if a == "--config" {
            override_dir = args.next();
        }
    }
    match override_dir {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from(".")),
    }
}

/// The data dir (spool, cache, PIN lockout) — `%ProgramData%\kiosk\` (spec §4),
/// never operator-overridden. The same rule as kiosk-main's `resolve_data_dir`:
/// the launcher's `spool/launcher` partition and the `spool/main` partition it
/// drains have to land in the same place.
fn resolve_data_dir() -> PathBuf {
    #[cfg(unix)]
    {
        PathBuf::from("/var/lib/kiosk")
    }
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("kiosk")
    }
}

/// The supervised binary: `kiosk-main` next to this exe.
fn resolve_main_exe(config_dir: &Path) -> PathBuf {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| config_dir.to_path_buf());
    dir.join(format!("kiosk-main{}", std::env::consts::EXE_SUFFIX))
}

/// Read and parse `kiosk.ini`, or `None` with a stderr note.
///
/// A missing/invalid ini is NOT fatal here, deliberately: the launcher's job is
/// to keep a screen lit, and a supervisor that refuses to start guarantees a
/// black screen, while one that starts with the spec's default watchdog timings
/// still supervises. The cost is that this run has no telemetry — the same trade
/// kiosk-main makes when its own credential is unreadable.
///
/// Both degraded paths also drop a `startup-degraded.txt` breadcrumb in the data
/// dir (see [`supervisor::breadcrumb`]): under a Scheduled Task these `eprintln!`s have
/// no console to reach, and a device that supervises perfectly while reporting
/// nothing must not look healthy to the fleet.
fn load_bootstrap(config_dir: &Path, data_dir: &Path) -> Option<BootstrapConfig> {
    let path = config_dir.join("kiosk.ini");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            supervisor::breadcrumb(
                data_dir,
                "config",
                &format!("cannot read {}: {e}", path.display()),
            );
            eprintln!(
                "kiosk-launcher: cannot read {} ({e}); supervising with default timings and no telemetry",
                path.display()
            );
            return None;
        }
    };
    match BootstrapConfig::parse(&text) {
        Ok(b) => Some(b),
        Err(e) => {
            supervisor::breadcrumb(
                data_dir,
                "config",
                &format!("{} is not a valid kiosk.ini: {e}", path.display()),
            );
            eprintln!(
                "kiosk-launcher: {} is not a valid kiosk.ini ({e}); supervising with default timings and no telemetry",
                path.display()
            );
            None
        }
    }
}

fn healthy_run_s(bootstrap: Option<&BootstrapConfig>) -> u64 {
    // Without an ini: `BootstrapConfig::parse`'s own default (spec §5.1).
    bootstrap.map_or(120, |b| b.healthy_run_s)
}

fn main() {
    // Degraded-start warnings raised before `Supervisor::new` ran, replayed
    // as breadcrumbs once it does — see where they're drained below.
    let mut degraded: Vec<(&str, String)> = Vec::new();

    // FIRST, before ANY side effect: nothing above this point touches a file
    // or spawns a child, so a second launcher exits
    // without disturbing a single byte of the running one's state.
    //
    // The token is bound for the whole of `main` and never dropped (this
    // function ends in `process::exit`). It must NEVER become `let _ = ...`:
    // that closes the handle immediately and frees the name, disarming the
    // check for the next launcher that starts.
    let _single_instance = match job::acquire_single_instance() {
        Ok(Some(token)) => Some(token),
        // A peer supervises. Deliberate clean exit — a success, not a failure.
        Ok(None) => {
            eprintln!("kiosk-launcher: another kiosk-launcher is running; exiting");
            std::process::exit(0);
        }
        // The mutex could not be CREATED (e.g. no SeCreateGlobalPrivilege for
        // the `Global\` namespace). Distinct from already-held on purpose:
        // conflating them would make the launcher silently refuse to start,
        // which is the black screen this binary exists to prevent. Never block
        // boot on a hardening failure.
        Err(e) => {
            eprintln!(
                "kiosk-launcher: single-instance mutex unavailable ({e}); \
                 continuing without double-start protection"
            );
            degraded.push(("mutex", e.to_string()));
            None
        }
    };

    // kiosk-main inherits this. Without it, Windows can hold a broken start or a crash open
    // behind a message box that nobody can click, and the launcher would wait for it forever.
    #[cfg(windows)]
    // Safety: a plain Win32 call that only sets flags on this process.
    unsafe {
        use windows::Win32::System::Diagnostics::Debug::{
            SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX,
        };
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }

    let config_dir = resolve_config_dir(std::env::args());
    let data_dir = resolve_data_dir();
    let bootstrap = load_bootstrap(&config_dir, &data_dir);
    let exe = resolve_main_exe(&config_dir);

    // The kill-on-close job the supervisor assigns every child to. A failure here is
    // WARNING + continue: the launcher supervises exactly as it did before
    // P1-F1, it just can't take the child with it when it dies unexpectedly.
    let job = match job::Job::create() {
        Ok(job) => Some(job),
        Err(e) => {
            eprintln!(
                "kiosk-launcher: job object unavailable ({e}); a supervised \
                 kiosk-main will survive an unexpected launcher death"
            );
            degraded.push(("job", e.to_string()));
            None
        }
    };

    let watchdog = Watchdog::new(healthy_run_s(bootstrap.as_ref()));
    let mut supervisor =
        supervisor::Supervisor::new(exe, config_dir, data_dir.clone(), bootstrap.as_ref(), job);

    // Replayed only NOW: `Supervisor::new` deletes `startup-degraded.txt` when telemetry is
    // healthy, so a breadcrumb written earlier would be silently erased.
    //
    // `_if_absent`: a `config`/`telemetry` failure this boot is strictly more
    // severe than losing kill-on-close, and the file only holds one line.
    for (reason, detail) in &degraded {
        supervisor::breadcrumb_if_absent(&data_dir, reason, detail);
    }

    std::process::exit(supervisor.run(watchdog));
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiosk_core::config::schema::RemoteConfig;
    use kiosk_core::memory::MEM_CAP_N;

    fn args(items: &[&str]) -> std::vec::IntoIter<String> {
        items
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn mem_cap_dwell_exceeds_the_launchers_healthy_run_window() {
        let dwell = MEM_CAP_N as u64 * RemoteConfig::default().logging.health_sample_s;
        assert!(
            dwell > healthy_run_s(None),
            "a memory-cap exit must land after the crash-loop window has been cleared"
        );
    }

    #[test]
    fn config_flag_overrides_the_install_dir() {
        assert_eq!(
            resolve_config_dir(args(&["kiosk-launcher", "--config", r"D:\kiosk"])),
            PathBuf::from(r"D:\kiosk")
        );
    }

    #[test]
    fn without_the_flag_the_install_dir_is_the_exes_own_directory() {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .expect("the test binary has a parent directory");
        assert_eq!(resolve_config_dir(args(&["kiosk-launcher"])), exe_dir);
    }

    #[test]
    fn the_ini_sets_what_counts_as_a_healthy_run() {
        let ini = "[kiosk]\nconfig_url = https://e/c.json\nsite = s\nproject_id = p\n\
                   credential = c.json\nhealthy_run_s = 300\n\n\
                   [bootstrap]\nurl = https://app.example.com/\n";
        let b = BootstrapConfig::parse(ini).expect("valid ini");
        assert_eq!(healthy_run_s(Some(&b)), 300);
        assert_eq!(healthy_run_s(None), 120);
    }
}
