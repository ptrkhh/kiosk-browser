//! RT-13 (spec §10): the real supervisor running a real child process (`rt13-mock-main`).
//! Which exit means what, and how long to wait, is unit-tested in `kiosk_core::watchdog`.

use std::path::Path;
use std::time::{Duration, Instant};

use kiosk_core::watchdog::Watchdog;
use kiosk_launcher::supervisor::Supervisor;

/// Supervises a child that ends with these exit codes, one per start. Returns the launcher's
/// own exit code and the arguments of every start.
fn supervise(watchdog: Watchdog, exit_codes: &str) -> (i32, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("script.txt"), exit_codes).unwrap();
    let code = Supervisor::new(
        Path::new(env!("CARGO_BIN_EXE_rt13-mock-main")).to_path_buf(),
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
        None,
        None,
    )
    .run(watchdog);
    let starts = std::fs::read_to_string(dir.path().join("starts.txt")).unwrap();
    (code, starts.lines().map(str::to_string).collect())
}

#[test]
fn a_child_that_ends_is_started_again_until_staff_leave() {
    let started = Instant::now();
    let (code, starts) = supervise(Watchdog::new(3600), "7\n0\n86\n");
    assert_eq!(code, 86, "the launcher passes the staff exit on");
    assert_eq!(starts.len(), 3, "{starts:?}");
    assert!(starts.iter().all(|args| !args.contains("--safe")));
    assert!(
        started.elapsed() >= Duration::from_secs(3),
        "waits 1 s, then 2 s"
    );
}

#[test]
fn safe_mode_starts_the_child_with_the_safe_flag() {
    let mut watchdog = Watchdog::new(3600);
    for now in 1..=6 {
        watchdog.on_exit(1, 1, now);
    }
    let (code, starts) = supervise(watchdog, "86\n");
    assert_eq!(code, 86);
    assert!(starts[0].ends_with("--safe"), "{starts:?}");
}
