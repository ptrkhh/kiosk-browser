//! Runs kiosk-main: starts it, waits for it to end, and starts it again. When to wait and
//! when to use safe mode is decided by `kiosk_core::watchdog`; that a hung app ends at all is
//! up to the app itself (`kiosk-main/src/selfwatch.rs`).
//!
//! It also owns the launcher's Logger stack (the same P1-B primitives kiosk-main
//! wires in its `telemetry` module, over the launcher's OWN spool partition —
//! `<data>/spool/launcher`, spec arch-01: one writer per partition, so no
//! cross-process lock is needed). Telemetry is `try`-based throughout: a logging
//! failure is swallowed, never propagated, and never takes down the supervisor.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiosk_core::config::bootstrap::BootstrapConfig;
use kiosk_core::config::schema::Logging;
use kiosk_core::logging::auth::{ServiceAccount, TokenSource};
use kiosk_core::logging::client::GclClient;
use kiosk_core::logging::entry::EntryContext;
use kiosk_core::logging::spool::{Spool, SpoolConfig};
use kiosk_core::logging::time::TrustedClock;
use kiosk_core::logging::transport::{ReqwestTransport, Transport};
use kiosk_core::logging::{Logger, MAX_BATCH};
use kiosk_core::watchdog::{Watchdog, WatchdogEvent, EXIT_STAFF};
use serde_json::{Map, Value};

use crate::clock::{now, wall_clock};
use crate::credential_acl;
use crate::job::Job;

/// The exact message SEC-09's launcher gate reports (mirrors kiosk-main's boot
/// gate — same wording, same fault, two separate binaries reading the same
/// credential). Surfaces via `build_telemetry`'s `Err`, which `Supervisor::new`
/// already treats exactly like any other degraded-telemetry start: breadcrumb,
/// `telemetry: None`, supervision continues unaffected.
const CREDENTIAL_PERMISSIONS_MESSAGE: &str =
    "credential file permissions are not owner-only — refusing to load";

/// The launcher's telemetry: its own `Logger` (spooling to `spool/launcher`) plus
/// a second `GclClient`, on its own thread, used only to drain a dead main's orphaned spool. Both share
/// one `TrustedClock` so a skew observed on either path is known to both.
struct Telemetry {
    logger: Logger,
    /// Wakes the thread that uploads a dead main's logs (see [`spawn_uploader`]).
    uploads: Sender<()>,
}

/// The launcher's spool partition (spec arch-01). `Spool::open` appends its own
/// `spool/` component, so the partition root is what's passed here.
const LAUNCHER_PARTITION: &str = "launcher";
/// kiosk-main's live partition. NEVER drained in place — it is renamed first, so
/// each partition keeps exactly one writer and one drainer.
const MAIN_PARTITION: &str = "main";
/// Where a dead main's partition is moved to before it is drained. Two names, because the
/// next main can die too while the previous upload still runs; no more, because each folder
/// can hold `spool_max_mb` and a device that keeps crashing offline must not fill its disk.
const ORPHAN_DIRS: [&str; 2] = ["spool.orphaned", "spool.orphaned.1"];

/// Assembles the launcher's Logger stack. Mirrors kiosk-main's `telemetry::build`
/// (same P1-B primitives, same spec defaults) rather than extracting a shared
/// abstraction across the two binaries: the two stacks differ in partition,
/// context and lifecycle, and one of them is a Tauri app.
///
/// `Err` is not fatal to the launcher — see [`Supervisor::new`].
fn build_telemetry(
    bootstrap: &BootstrapConfig,
    config_dir: &Path,
    data_dir: &Path,
    machine_id: Option<&str>,
) -> Result<Telemetry, Box<dyn std::error::Error>> {
    // The ini's `credential` names a file next to `kiosk.ini` (spec §4), not
    // inline JSON — same resolution kiosk-main does.
    let credential_path = config_dir.join(&bootstrap.credential);

    // SEC-09 launcher gate: verify the DACL before ever reading the credential's
    // contents. `Ok(false)`/`Err` (fail closed) surfaces as an `Err` here, which
    // `Supervisor::new` already treats exactly like a missing/malformed
    // credential — `telemetry: None`, a breadcrumb, and supervision is untouched because
    // it never needs `self.telemetry`. The explicit local MVP bypass flag
    // skips only this gate; file reading and JSON parsing still apply.
    if bootstrap.allow_insecure_credential_permissions {
        eprintln!(
            "kiosk-launcher: WARNING: credential ACL check bypassed by allow_insecure_credential_permissions"
        );
    }
    if !bootstrap.allow_insecure_credential_permissions
        && credential_acl::is_violation(credential_acl::credential_is_owner_only(&credential_path))
    {
        return Err(CREDENTIAL_PERMISSIONS_MESSAGE.into());
    }

    let credential_json = std::fs::read_to_string(&credential_path)?;
    let service_account = ServiceAccount::from_json(&credential_json)?;
    let device_id =
        kiosk_core::identity::effective_device_id(bootstrap.device_id.as_deref(), machine_id)?;

    let clock = TrustedClock::new();
    // 3s, deliberately SHORTER than kiosk-main's 10s. `Supervisor::log`
    // calls `Logger::flush` synchronously on the single supervise thread, and
    // `flush` does not honour the `retry_after` backoff that `Logger::tick`
    // does — so an OFFLINE device would pay the full timeout twice (token +
    // entries:write) on every watchdog event, parking the supervisor for ~20s
    // per restart and delaying both respawns and the exit-86 handoff. The
    // launcher's entries are rare and spooled: a dropped delivery attempt costs
    // nothing (the next flush retries from the spool), an unresponsive
    // supervisor costs the screen. P2: give the sink a flush thread, or route
    // it through `Logger::tick` so the backoff applies, and this can go back up.
    let transport: Arc<dyn Transport> = Arc::new(ReqwestTransport::new(Duration::from_secs(3))?);
    let token_source = TokenSource::new(service_account, transport.clone(), clock.clone());
    let client = GclClient::new(token_source, transport.clone(), clock.clone());
    // Deliberately NOT the Logger's client: `Logger` owns its own, and the orphan
    // drain writes entries kiosk-main already stamped (its device/site context,
    // its insertIds) rather than anything this process authored.
    let drain_client = GclClient::new(
        TokenSource::new(
            ServiceAccount::from_json(&credential_json)?,
            transport.clone(),
            clock.clone(),
        ),
        transport,
        clock.clone(),
    );

    // Spec defaults, single-sourced from kiosk-core's `Logging` exactly as
    // kiosk-main does: the launcher never fetches remote config.
    let logging = Logging::default();
    let spool = Spool::open(
        &data_dir.join("spool").join(LAUNCHER_PARTITION),
        SpoolConfig::from_logging(&logging),
    )?;
    let ctx = EntryContext {
        project_id: bootstrap.project_id.clone(),
        device_id,
        site: bootstrap.site.clone(),
        region: bootstrap
            .region
            .clone()
            .unwrap_or_else(|| bootstrap.site.clone()),
        app_version: kiosk_core::app_version().to_string(),
        config_revision: None,
        url_detail: logging.url_detail,
    };
    let logger = Logger::new(
        ctx,
        spool,
        client,
        kiosk_core::logging::ratelimit::RateLimiter::new(clock.clone()),
        clock,
    );
    let uploads = spawn_uploader(data_dir.to_path_buf(), drain_client);
    // Whatever the previous launcher did not finish uploading.
    let _ = uploads.send(());
    Ok(Telemetry { logger, uploads })
}

/// Operator-facing breadcrumb file for a degraded start (`<data>/startup-degraded.txt`).
///
/// Under a Scheduled Task or an MSI-installed service there is NO console, so the
/// `eprintln!`s on these paths go nowhere and a telemetry-dead device is
/// indistinguishable from a healthy one. This file is the signal that survives
/// having no console — same discipline as kiosk-main's `crash-panic.txt`: data
/// dir, plain text, `File::create` (truncating, last-writer-wins), and every
/// failure swallowed, because diagnostics must never be able to stop the
/// supervisor from starting.
///
/// Format: exactly one line, `<unix_seconds> <reason>: <detail>`.
/// `reason` is a stable enumerated token (`config`, `telemetry`); `detail` is the
/// underlying error's Display. Readers must tolerate the file being missing,
/// empty, or truncated.
///
/// Lifecycle: written on any degraded start, removed on the next fully-healthy
/// start (bootstrap config parsed AND telemetry built). Presence therefore means
/// "the LAST boot was degraded", not "some boot, once, was degraded" — a fleet
/// check must read it that way.
pub fn breadcrumb(data_dir: &Path, reason: &str, detail: &str) {
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(mut f) = std::fs::File::create(data_dir.join(DEGRADED_FILE)) {
        use std::io::Write;
        let _ = writeln!(f, "{} {reason}: {detail}", wall_clock());
        let _ = f.sync_all();
    }
}

/// See [`breadcrumb`]. Operator-facing contract — do not rename.
pub const DEGRADED_FILE: &str = "startup-degraded.txt";

/// Like [`breadcrumb`], but never overwrites one already written this boot.
///
/// The file is a single line and `breadcrumb` truncates, so it is
/// last-writer-wins. The supervision-hardening warnings (`job`, `mutex`) are
/// the LEAST severe things that write it — a device that cannot read its
/// `kiosk.ini` has no telemetry at all and no way to be told so — and must not
/// bury a louder one that a `config`/`telemetry` failure already left.
pub fn breadcrumb_if_absent(data_dir: &Path, reason: &str, detail: &str) {
    if !data_dir.join(DEGRADED_FILE).exists() {
        breadcrumb(data_dir, reason, detail);
    }
}

/// The enumerated jsonPayload for a `watchdog.*` entry. Only the fields the FSM
/// actually carries — no free-form content ever reaches telemetry.
pub fn fields_for(e: &WatchdogEvent) -> Map<String, Value> {
    let mut f = Map::new();
    match e {
        WatchdogEvent::Restart {
            code,
            backoff_s,
            cause,
        } => {
            f.insert("code".into(), Value::from(*code));
            f.insert("backoff_s".into(), Value::from(*backoff_s));
            f.insert("cause".into(), Value::from(*cause));
        }
        WatchdogEvent::Hang | WatchdogEvent::SafeMode | WatchdogEvent::SafeModeFailed => {}
    }
    f
}

fn spool_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Drains one already-renamed orphan partition, removing it once it is empty.
/// Returns the number of entries delivered.
fn drain_dir(dir: &Path, client: &mut GclClient) -> io::Result<usize> {
    let mut spool =
        Spool::open(dir, SpoolConfig::from_logging(&Logging::default())).map_err(spool_err)?;
    let mut delivered = 0usize;
    loop {
        let batch = spool.drain_batch(MAX_BATCH).map_err(spool_err)?;
        if batch.is_empty() {
            break;
        }
        client.write(&batch).map_err(spool_err)?;
        // Trust `commit_drained`, never `batch.len()`: an acked entry sitting
        // behind a still-unacked one stays on disk, so only the committed count
        // is honest about what actually left this device.
        let committed = spool.commit_drained(&batch).map_err(spool_err)?;
        delivered += committed;
        if committed == 0 {
            // A blocked commit prefix (see `Logger::flush`'s poison-entry notes)
            // would otherwise re-drain the same batch forever. Return WITHOUT
            // removing the directory: everything behind the poison prefix is
            // still undelivered, and the next restart retries the partition.
            return Ok(delivered);
        }
    }
    // Fully drained: the partition has served its purpose.
    std::fs::remove_dir_all(dir)?;
    Ok(delivered)
}

/// Move kiosk-main's dead spool partition aside, so the next main starts a fresh one and
/// the upload never touches a live partition: every partition keeps exactly one writer and
/// one drainer, and no cross-process lock is needed (spec arch-01).
///
/// A missing partition is fine. With every orphan name taken the partition stays where it
/// is, and the next main appends to it under its normal size limit.
fn set_aside(data_dir: &Path) -> io::Result<()> {
    let live = data_dir.join("spool").join(MAIN_PARTITION);
    if !live.exists() {
        return Ok(());
    }
    match ORPHAN_DIRS
        .iter()
        .map(|name| data_dir.join(name))
        .find(|orphan| !orphan.exists())
    {
        Some(orphan) => std::fs::rename(&live, &orphan),
        None => Ok(()),
    }
}

/// Deliver every partition [`set_aside`] left behind, one at a time (spec TEL-10: main's
/// pre-death context reaches Cloud Logging even though main is gone). Returns the number of
/// entries delivered. A partition that fails is kept for the next attempt.
fn drain_orphans(data_dir: &Path, client: &mut GclClient) -> usize {
    let mut delivered = 0;
    for orphan in ORPHAN_DIRS.iter().map(|name| data_dir.join(name)) {
        if !orphan.exists() {
            continue;
        }
        match drain_dir(&orphan, client) {
            Ok(n) => delivered += n,
            // A lost drain is not fatal (design.md, "Error handling").
            Err(e) => eprintln!("kiosk-launcher: orphan spool drain failed: {e}"),
        }
    }
    delivered
}

/// The upload runs on its own thread: after days offline it can take minutes, and the screen
/// is black until the supervise loop gets to the respawn.
fn spawn_uploader(data_dir: PathBuf, mut client: GclClient) -> Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            drain_orphans(&data_dir, &mut client);
        }
    });
    tx
}

/// What `run_main` reports when there was no process, or no way to wait for it.
const NOT_STARTED: i32 = -1;

/// Terminated by signal N -> `128 + N`, the shell convention, so an operator reading
/// `watchdog.restart` can tell SIGKILL (137) from SIGSEGV (139).
fn exit_code_of(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(NOT_STARTED)
}

pub struct Supervisor {
    exe: PathBuf,
    config_dir: PathBuf,
    data_dir: PathBuf,
    /// The kill-on-close Job Object every child is assigned to, so an unexpected launcher
    /// death (taskkill, panic, fast shutdown) takes kiosk-main with it instead of leaving an
    /// unsupervised full-screen orphan. Owned here because it fires when its last handle
    /// closes: a `Job` dropped early kills the kiosk on the spot. `None` when it could not be
    /// created at startup.
    job: Option<Job>,
    /// `None` when the credential/config could not be read: the supervisor runs
    /// blind rather than refusing to start (a black screen is worse than a
    /// telemetry gap — the same trade kiosk-main makes with `Telemetry::disabled`).
    telemetry: Option<Telemetry>,
}

/// Waits for the app to end and calls `tick` about every `every` meanwhile.
fn wait_ticking(
    child: &mut Child,
    every: Duration,
    mut tick: impl FnMut(),
) -> std::io::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        tick();
        std::thread::sleep(every);
    }
}

impl Supervisor {
    pub fn new(
        exe: PathBuf,
        config_dir: PathBuf,
        data_dir: PathBuf,
        bootstrap: Option<&BootstrapConfig>,
        job: Option<Job>,
    ) -> Supervisor {
        let machine_id = crate::machine_id::machine_id();
        let telemetry = bootstrap.and_then(|b| {
            match build_telemetry(b, &config_dir, &data_dir, machine_id.as_deref()) {
                Ok(t) => {
                    // Bootstrap parsed AND telemetry built: this boot took no
                    // degraded path, so any breadcrumb left by a PAST degraded boot
                    // is now stale. Best-effort, same as `breadcrumb` itself — a
                    // failed delete must never affect startup.
                    let _ = std::fs::remove_file(data_dir.join(DEGRADED_FILE));
                    Some(t)
                }
                Err(e) => {
                    eprintln!("kiosk-launcher: telemetry disabled ({e}); supervising without it");
                    breadcrumb(&data_dir, "telemetry", &e.to_string());
                    None
                }
            }
        });
        Supervisor {
            exe,
            config_dir,
            data_dir,
            job,
            telemetry,
        }
    }

    /// Keeps kiosk-main running until staff leave the kiosk. Returns the launcher's exit code.
    pub fn run(&mut self, mut watchdog: Watchdog) -> i32 {
        loop {
            let started = now();
            let code = self.run_main(watchdog.safe());
            let ended = Instant::now();
            if code == EXIT_STAFF {
                if let Some(t) = self.telemetry.as_mut() {
                    let _ = t.logger.flush();
                }
                return code;
            }
            let (events, wait_s) = watchdog.on_exit(code, now() - started, now());
            self.upload_dead_spool();
            for event in &events {
                self.log(event);
            }
            // Logging can take seconds on a bad network. That time counts as waiting.
            std::thread::sleep(Duration::from_secs(wait_s).saturating_sub(ended.elapsed()));
        }
    }

    /// Runs kiosk-main once and returns its exit code.
    fn run_main(&mut self, safe: bool) -> i32 {
        let mut cmd = Command::new(&self.exe);
        cmd.arg("--config").arg(&self.config_dir);
        if safe {
            cmd.arg("--safe");
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!(
                    "kiosk-launcher: spawning {} failed: {e}",
                    self.exe.display()
                );
                return NOT_STARTED;
            }
        };
        // ACCEPTED RACE (P1): the child already runs, so a launcher death right here would
        // leave it behind. Closing that needs CREATE_SUSPENDED plus a resume, and
        // `std::process::Child` exposes no thread handle to resume.
        if let Some(job) = self.job.as_ref() {
            if let Err(e) = job.assign(&child) {
                // WARNING + continue: assignment can legitimately fail under some
                // CI/container/debugger job configurations.
                eprintln!(
                    "kiosk-launcher: could not assign kiosk-main (pid {}) to the job object ({e}); it will survive an unexpected launcher death",
                    child.id()
                );
                breadcrumb_if_absent(&self.data_dir, "job", &e.to_string());
            }
        }
        let waited = wait_ticking(&mut child, Duration::from_secs(1), || {
            if let Some(t) = self.telemetry.as_mut() {
                t.logger.tick();
            }
        });
        match waited {
            Ok(status) => exit_code_of(status),
            Err(e) => {
                eprintln!("kiosk-launcher: waiting for kiosk-main failed: {e}");
                let _ = child.kill(); // never two of them on one screen
                NOT_STARTED
            }
        }
    }

    fn upload_dead_spool(&self) {
        if let Some(t) = self.telemetry.as_ref() {
            if let Err(e) = set_aside(&self.data_dir) {
                eprintln!("kiosk-launcher: moving the dead spool aside failed: {e}");
            }
            let _ = t.uploads.send(());
        }
    }

    fn log(&mut self, e: &WatchdogEvent) {
        let Some(t) = self.telemetry.as_mut() else {
            return;
        };
        t.logger.log(e.log_event(), fields_for(e));
        // Now, not on the next tick: a restart loop has to be reported while it goes on. If
        // this fails, `run_main` keeps trying.
        let _ = t.logger.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiosk_core::config::schema::UrlDetail;
    use kiosk_core::logging::client::ENTRIES_WRITE_URL;
    use kiosk_core::logging::entry::LogEntry;
    use kiosk_core::logging::event::Event as LogEvent;
    use kiosk_core::logging::ratelimit::RateLimiter;
    use kiosk_core::logging::transport::{HttpResponse, TransportError};
    use std::sync::Mutex;

    /// An upload that failed must be retried while the app runs: the next restart can be
    /// months away.
    #[cfg(unix)]
    #[test]
    fn the_logger_keeps_ticking_while_the_app_runs() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 0.3; exit 7"])
            .spawn()
            .unwrap();
        let mut ticks = 0;
        let status = wait_ticking(&mut child, Duration::from_millis(20), || ticks += 1).unwrap();
        assert_eq!(status.code(), Some(7));
        assert!(ticks > 1, "ticked {ticks} times");
    }

    /// A fake `Transport` that records every body posted to `entries:write` and
    /// answers the token endpoint with a canned bearer token — mirrors kiosk-main's
    /// `telemetry::tests::FakeTransport` (URL-routed, no live network).
    struct FakeTransport {
        writes: Mutex<Vec<String>>,
    }

    impl FakeTransport {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                writes: Mutex::new(Vec::new()),
            })
        }
        /// Every `insertId` that reached `entries:write`, in post order.
        fn insert_ids(&self) -> Vec<String> {
            self.writes
                .lock()
                .unwrap()
                .iter()
                .flat_map(|body| {
                    let v: Value = serde_json::from_str(body).unwrap();
                    v["entries"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|e| e["insertId"].as_str().unwrap().to_string())
                        .collect::<Vec<_>>()
                })
                .collect()
        }
    }

    impl Transport for FakeTransport {
        fn post(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, TransportError> {
            if url == ENTRIES_WRITE_URL {
                self.writes.lock().unwrap().push(body.to_string());
                return Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: "{}".into(),
                });
            }
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: r#"{"access_token":"ya29.TEST","expires_in":3600}"#.into(),
            })
        }
    }

    /// A real, runtime-generated RSA keypair — never a committed fixture (a
    /// `-----BEGIN PRIVATE KEY-----` in the repo is the highest-signal pattern
    /// secret scanners hunt for). It has to be a key that actually PARSES and
    /// SIGNS: the drain path calls `GclClient::write`, which mints a service-
    /// account JWT locally (`TokenSource::mint` -> `sign_assertion`) before the
    /// fake transport ever sees a request. Generated ONCE per test binary —
    /// 2048-bit keygen in a debug build costs tens of seconds.
    static TEST_KEY_PEM: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        use rsa::pkcs8::{EncodePrivateKey, LineEnding};
        use rsa::RsaPrivateKey;

        RsaPrivateKey::new(&mut rand::thread_rng(), 2048)
            .expect("generate test RSA key")
            .to_pkcs8_pem(LineEnding::LF)
            .expect("encode private pem")
            .to_string()
    });

    fn test_service_account() -> ServiceAccount {
        let private_pem = &*TEST_KEY_PEM;
        ServiceAccount::from_json(
            &serde_json::json!({
                "private_key": private_pem,
                "client_email": "kiosk-logger@test-project.iam.gserviceaccount.com",
                "token_uri": "https://oauth2.googleapis.com/token",
            })
            .to_string(),
        )
        .expect("fixture service account JSON parses")
    }

    fn established_clock() -> TrustedClock {
        let c = TrustedClock::new();
        c.observe_http_date("Sun, 12 Jul 2026 08:30:00 GMT")
            .expect("valid HTTP date");
        c
    }

    fn fake_client(transport: Arc<FakeTransport>) -> GclClient {
        let clock = established_clock();
        GclClient::new(
            TokenSource::new(test_service_account(), transport.clone(), clock.clone()),
            transport,
            clock,
        )
    }

    /// Writes `n` entries into `<data>/spool/main`, exactly as a live kiosk-main
    /// would (a real `Logger` over that partition), and leaves them uncommitted.
    fn spool_main_entries(data_dir: &Path, n: usize) {
        let clock = established_clock();
        let spool = Spool::open(
            &data_dir.join("spool").join(MAIN_PARTITION),
            SpoolConfig::from_logging(&Logging::default()),
        )
        .expect("main partition opens");
        let mut logger = Logger::new(
            EntryContext {
                project_id: "proj".into(),
                device_id: "lobby-01".into(),
                site: "hq".into(),
                region: "hq".into(),
                app_version: "0.1.0".into(),
                config_revision: None,
                url_detail: UrlDetail::Path,
            },
            spool,
            fake_client(FakeTransport::new()),
            RateLimiter::new(clock.clone()),
            clock,
        );
        for _ in 0..n {
            logger.log(LogEvent::AppStart, Map::new());
        }
    }

    /// Brief Step 1: a dead main's partition is moved aside and delivered, and
    /// `spool/main` is gone afterwards — never drained in place.
    #[test]
    fn drain_orphan_renames_main_and_delivers_its_entries() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        spool_main_entries(data, 3);

        let transport = FakeTransport::new();
        let mut client = fake_client(transport.clone());
        set_aside(data).expect("rename succeeds");
        let n = drain_orphans(data, &mut client);

        assert_eq!(n, 3, "every spooled entry must be delivered");
        assert!(
            !data.join("spool").join(MAIN_PARTITION).exists(),
            "main's live partition must be renamed away, never drained in place"
        );
        assert_eq!(
            transport.insert_ids(),
            vec![
                "lobby-01-1".to_string(),
                "lobby-01-2".to_string(),
                "lobby-01-3".to_string()
            ],
            "the entries that reached the wire must be main's own, insertIds intact"
        );
        assert!(
            !data.join(ORPHAN_DIRS[0]).exists(),
            "a fully drained orphan partition is removed"
        );
    }

    /// A device that never had a main partition (first boot) must not error.
    #[test]
    fn drain_orphan_with_no_main_partition_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        let transport = FakeTransport::new();
        let mut client = fake_client(transport.clone());

        set_aside(dir.path()).unwrap();
        assert_eq!(drain_orphans(dir.path(), &mut client), 0);
        assert!(transport.insert_ids().is_empty());
    }

    /// The upload runs while the next main is already logging: it must deliver every waiting
    /// partition and leave the live one alone.
    #[test]
    fn waiting_partitions_are_all_delivered_and_the_live_one_is_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        for entries in [2, 1] {
            spool_main_entries(data, entries);
            set_aside(data).unwrap();
        }
        spool_main_entries(data, 5); // the restarted main

        let transport = FakeTransport::new();
        let n = drain_orphans(data, &mut fake_client(transport.clone()));

        assert_eq!(n, 3);
        assert_eq!(transport.insert_ids().len(), 3);
        assert!(data.join("spool").join(MAIN_PARTITION).exists());
        assert!(ORPHAN_DIRS.iter().all(|name| !data.join(name).exists()));
    }

    /// Offline and crashing for days must not fill the disk: past the cap, main keeps its
    /// own size-limited partition.
    #[test]
    fn a_dead_partition_stays_in_place_once_too_many_are_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        for _ in 0..ORPHAN_DIRS.len() + 1 {
            spool_main_entries(data, 1);
            set_aside(data).unwrap();
        }
        assert!(ORPHAN_DIRS.iter().all(|name| data.join(name).exists()));
        assert!(data.join("spool").join(MAIN_PARTITION).exists());
    }

    /// The screen is black until the respawn, so a slow upload must not hold it up.
    #[test]
    fn a_restart_does_not_wait_for_the_upload() {
        struct SlowTransport(Arc<FakeTransport>);
        impl Transport for SlowTransport {
            fn post(
                &self,
                url: &str,
                headers: &[(&str, &str)],
                body: &str,
            ) -> Result<HttpResponse, TransportError> {
                std::thread::sleep(Duration::from_secs(1));
                self.0.post(url, headers, body)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        spool_main_entries(data, 1);
        let inner = FakeTransport::new();
        let slow = Arc::new(SlowTransport(inner.clone()));
        let clock = established_clock();
        let client = GclClient::new(
            TokenSource::new(test_service_account(), slow.clone(), clock.clone()),
            slow,
            clock,
        );
        let uploads = spawn_uploader(data.to_path_buf(), client);

        let started = std::time::Instant::now();
        set_aside(data).unwrap();
        uploads.send(()).unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));

        let deadline = started + Duration::from_secs(20);
        while inner.insert_ids().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(inner.insert_ids().len(), 1, "still delivered, only later");
    }

    /// A poisoned commit prefix must NOT cost the operator the entries behind it.
    ///
    /// The poison is built the way `Spool` actually produces one: `drain_batch`
    /// takes up to `MAX_BATCH` from EACH ring, merges, sorts by `(timestamp,
    /// insert_id)` and truncates back to `MAX_BATCH`. Give each ring 100 entries
    /// whose FIRST on-disk line is the newest, and the global truncate cuts both
    /// heads — so `Ring::commit` stops dead at line 0 in both rings and
    /// `commit_drained` returns 0 for a full 100-entry batch.
    #[test]
    fn a_blocked_commit_prefix_keeps_the_partition_and_reports_zero_delivered() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        {
            let mut spool = Spool::open(
                &data.join("spool").join(MAIN_PARTITION),
                SpoolConfig::from_logging(&Logging::default()),
            )
            .expect("main partition opens");
            let ctx = EntryContext {
                project_id: "proj".into(),
                device_id: "x".into(),
                site: "hq".into(),
                region: "hq".into(),
                app_version: "0.1.0".into(),
                config_revision: None,
                url_detail: UrlDetail::Path,
            };
            let clock = established_clock();
            let mut seq = 1u64;
            // NavBlocked is WARNING (high ring), AppStart is INFO (low ring).
            for event in [LogEvent::NavBlocked, LogEvent::AppStart] {
                for i in 0..MAX_BATCH {
                    let mut e = LogEntry::new(event, &ctx, seq, &clock, Map::new());
                    seq += 1;
                    e.timestamp = Some(if i == 0 {
                        "2026-07-12T09:00:00+00:00".into() // the head: newest, so it sorts out of the batch
                    } else {
                        format!("2026-07-12T08:30:{:02}+00:00", i % 60)
                    });
                    spool.append(&e).expect("append");
                }
            }
        }

        let transport = FakeTransport::new();
        let mut client = fake_client(transport.clone());
        set_aside(data).expect("rename succeeds");
        let n = drain_orphans(data, &mut client);

        assert_eq!(
            n, 0,
            "the count must reflect committed entries only, not the batch that was posted"
        );
        assert!(
            data.join(ORPHAN_DIRS[0]).exists(),
            "a partition with undelivered entries behind a poison prefix must survive"
        );
        assert_eq!(
            transport.insert_ids().len(),
            MAX_BATCH,
            "one batch was posted, then the drain stopped instead of re-posting it forever"
        );
    }

    /// The degraded-start breadcrumb: one line, `<unix_seconds> <reason>: <detail>`,
    /// in the data dir — the operator-facing contract the P1-F runbook reads.
    /// A data dir that does not exist yet is created; an unwritable one is silent.
    #[test]
    fn a_degraded_start_leaves_a_readable_breadcrumb() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("kiosk"); // deliberately not created yet
        breadcrumb(
            &data,
            "config",
            "D:\\kiosk\\kiosk.ini is not a valid kiosk.ini: boom",
        );

        let text = std::fs::read_to_string(data.join(DEGRADED_FILE)).expect("breadcrumb written");
        let (ts, rest) = text
            .trim_end()
            .split_once(' ')
            .expect("`<ts> <reason>: <detail>`");
        assert!(
            ts.parse::<u64>().unwrap() > 1_700_000_000,
            "unix seconds, got {ts}"
        );
        assert_eq!(
            rest,
            "config: D:\\kiosk\\kiosk.ini is not a valid kiosk.ini: boom"
        );
        assert_eq!(text.lines().count(), 1, "exactly one line");
    }

    /// The hardening warnings are the least severe things that write the
    /// single-line breadcrumb, so they must claim it when it is free and leave
    /// it alone when a louder failure already has it — otherwise a device with
    /// an unreadable `kiosk.ini` (no telemetry AT ALL) reports itself to the
    /// operator as merely missing kill-on-close.
    #[test]
    fn breadcrumb_if_absent_never_buries_a_louder_warning() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();

        breadcrumb_if_absent(data, "job", "kill-on-close unavailable");
        let text = std::fs::read_to_string(data.join(DEGRADED_FILE)).unwrap();
        assert!(
            text.contains("job:"),
            "an unclaimed breadcrumb must be written, got {text:?}"
        );

        // A more severe failure claims the file...
        breadcrumb(data, "config", "cannot read kiosk.ini");
        // ...and a later hardening warning must not overwrite it.
        breadcrumb_if_absent(data, "mutex", "access denied");

        let text = std::fs::read_to_string(data.join(DEGRADED_FILE)).unwrap();
        assert!(
            text.contains("config:"),
            "the louder warning must survive, got {text:?}"
        );
    }

    /// A fully-healthy start (bootstrap parses AND telemetry builds) must clear a
    /// breadcrumb left by a PAST degraded boot — otherwise presence of the file
    /// stops meaning "the last boot was degraded" and a fixed device looks
    /// permanently sick to any fleet check shaped as "does this file exist".
    #[test]
    fn a_healthy_start_clears_a_pre_existing_breadcrumb() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();

        // A breadcrumb from some earlier, degraded boot.
        breadcrumb(
            &data_dir,
            "config",
            "stale, from a boot that has since healed",
        );
        assert!(data_dir.join(DEGRADED_FILE).exists());

        // A real, parseable credential next to `kiosk.ini`, exactly as
        // `build_telemetry` expects to find it. Forced owner-only (see
        // `force_owner_only_acl`'s doc): a fresh temp file's inherited ACL is not
        // guaranteed owner-only, and this test needs the SEC-09 gate to pass, not
        // merely the JSON to parse.
        let cred_path = config_dir.join("cred.json");
        std::fs::write(&cred_path, test_service_account_json()).unwrap();
        #[cfg(windows)]
        force_owner_only_acl(&cred_path);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(&cred_path, std::fs::Permissions::from_mode(0o600)).unwrap();
            if !credential_acl::credential_is_owner_only(&cred_path).unwrap_or(false) {
                eprintln!("skipping owner-only credential test on a mode-insensitive filesystem");
                return;
            }
        }
        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id = lobby-01\n\n[bootstrap]\nurl = https://app.example.com/\n",
        )
        .expect("valid ini");

        let supervisor = Supervisor::new(
            PathBuf::from("kiosk-main.exe"),
            config_dir,
            data_dir.clone(),
            Some(&bootstrap),
            None, // no job object: these tests only exercise the breadcrumb lifecycle
        );

        assert!(
            supervisor.telemetry.is_some(),
            "telemetry must have built successfully for this to be the healthy path under test"
        );
        assert!(
            !data_dir.join(DEGRADED_FILE).exists(),
            "a fully-healthy start must clear the stale breadcrumb"
        );
    }

    /// The degraded telemetry path (unreadable credential) must leave a
    /// pre-existing breadcrumb in place — only a fully-healthy start clears it.
    #[test]
    fn a_degraded_telemetry_start_leaves_a_pre_existing_breadcrumb() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        // No credential file written: `build_telemetry` fails reading it.

        breadcrumb(&data_dir, "config", "stale, still unresolved");
        assert!(data_dir.join(DEGRADED_FILE).exists());

        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = missing.json\ndevice_id = lobby-01\n\n[bootstrap]\nurl = https://app.example.com/\n",
        )
        .expect("valid ini");

        let supervisor = Supervisor::new(
            PathBuf::from("kiosk-main.exe"),
            config_dir,
            data_dir.clone(),
            Some(&bootstrap),
            None, // no job object: these tests only exercise the breadcrumb lifecycle
        );

        assert!(
            supervisor.telemetry.is_none(),
            "telemetry must have failed to build for this to be the degraded path under test"
        );
        assert!(
            data_dir.join(DEGRADED_FILE).exists(),
            "a degraded start must not erase a live warning"
        );
    }

    /// Forces `path` to an owner-only DACL (current user only) — mirrors
    /// `kiosk-main`'s `credential_acl::tests::credential_is_owner_only_reflects_real_dacl`
    /// fixture setup: a freshly created temp file's inherited ACL is NOT
    /// owner-only on a typical dev/CI host, so a test that needs a genuinely
    /// TRUSTED credential (or a controlled starting point before widening it)
    /// must force it rather than assume it.
    #[cfg(windows)]
    fn force_owner_only_acl(path: &Path) {
        use std::process::Command;

        let out = Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .expect("failed to spawn whoami");
        let sid = String::from_utf8_lossy(&out.stdout)
            .trim()
            .rsplit(',')
            .next()
            .expect("whoami /user csv output should have a SID field")
            .trim_matches('"')
            .to_string();

        assert!(Command::new("icacls")
            .arg(path)
            .arg("/setowner")
            .arg(format!("*{sid}"))
            .output()
            .expect("failed to spawn icacls /setowner")
            .status
            .success());
        assert!(Command::new("icacls")
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(format!("*{sid}:(F)"))
            // Not everything is inherited: on CI runners Administrators has its own entry.
            .args(["/remove:g", "*S-1-5-32-544"])
            .output()
            .expect("failed to spawn icacls /inheritance:r")
            .status
            .success());
    }

    /// Non-Windows coverage for the MVP escape hatch: a valid credential with
    /// group/world-readable mode still builds telemetry when the local config
    /// explicitly opts into bypassing the permission check.
    #[cfg(unix)]
    #[test]
    fn insecure_permission_bypass_allows_a_bad_mode_when_enabled() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        let cred_path = config_dir.join("cred.json");
        std::fs::write(&cred_path, test_service_account_json()).unwrap();
        std::fs::set_permissions(&cred_path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 0644 fixture credential");

        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id = lobby-01\n\
             allow_insecure_credential_permissions = true\n\n[bootstrap]\n\
             url = https://app.example.com/\n",
        )
        .expect("valid ini");

        assert!(
            build_telemetry(&bootstrap, &config_dir, &data_dir, None).is_ok(),
            "explicit permission bypass must allow telemetry with a valid credential"
        );
    }

    /// Windows-host: SEC-09 launcher gate. A credential whose DACL grants read to
    /// `BUILTIN\Users` (a non-owner principal) must refuse before the JSON is ever
    /// read, with the distinct owner-only message — not the generic
    /// `std::io::Error` a missing/malformed file would produce.
    #[cfg(windows)]
    #[test]
    fn build_telemetry_fails_closed_on_a_bad_credential_dacl() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        let cred_path = config_dir.join("cred.json");
        std::fs::write(&cred_path, test_service_account_json()).unwrap();
        force_owner_only_acl(&cred_path);

        let out = Command::new("icacls")
            .arg(&cred_path)
            .arg("/grant")
            .arg("*S-1-5-32-545:(R)")
            .output()
            .expect("failed to spawn icacls");
        assert!(
            out.status.success(),
            "icacls /grant failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id = lobby-01\n\n[bootstrap]\nurl = https://app.example.com/\n",
        )
        .expect("valid ini");

        match build_telemetry(&bootstrap, &config_dir, &data_dir, None) {
            Err(e) => assert_eq!(e.to_string(), CREDENTIAL_PERMISSIONS_MESSAGE),
            Ok(_) => panic!("a bad credential DACL must refuse to build telemetry"),
        }
    }

    /// Windows-host: the explicit local MVP bypass skips only the DACL gate;
    /// valid credential JSON must still build the telemetry stack.
    #[cfg(windows)]
    #[test]
    fn build_telemetry_allows_a_bad_credential_dacl_when_bypass_is_enabled() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        let cred_path = config_dir.join("cred.json");
        std::fs::write(&cred_path, test_service_account_json()).unwrap();
        force_owner_only_acl(&cred_path);

        let out = Command::new("icacls")
            .arg(&cred_path)
            .arg("/grant")
            .arg("*S-1-5-32-545:(R)")
            .output()
            .expect("failed to spawn icacls");
        assert!(
            out.status.success(),
            "icacls /grant failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id = lobby-01\n\
             allow_insecure_credential_permissions = true\n\n[bootstrap]\n\
             url = https://app.example.com/\n",
        )
        .expect("valid ini");

        assert!(
            build_telemetry(&bootstrap, &config_dir, &data_dir, None).is_ok(),
            "explicit permission bypass must allow telemetry with valid credential JSON"
        );
    }

    /// Both shipped sample configs leave `device_id` empty; the launcher must still log.
    #[test]
    fn an_empty_device_id_falls_back_to_the_machine_id() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("cred.json"), test_service_account_json()).unwrap();
        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id =\n\
             allow_insecure_credential_permissions = true\n\n[bootstrap]\n\
             url = https://app.example.com/\n",
        )
        .expect("valid ini");
        let build = |id| build_telemetry(&bootstrap, dir.path(), &dir.path().join("data"), id);
        assert!(build(None).is_err(), "premise: no id at all is refused");
        assert!(build(Some("machine-1")).is_ok());
    }

    /// The same bad-DACL credential, driven through `Supervisor::new` (not just
    /// `build_telemetry` directly): telemetry degrades to `None` and a breadcrumb
    /// is written — the launcher itself starts and would keep supervising exactly
    /// as the missing-credential path already does.
    #[cfg(windows)]
    #[test]
    fn a_bad_credential_dacl_degrades_telemetry_but_still_constructs_the_sink() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        let cred_path = config_dir.join("cred.json");
        std::fs::write(&cred_path, test_service_account_json()).unwrap();
        force_owner_only_acl(&cred_path);
        let out = Command::new("icacls")
            .arg(&cred_path)
            .arg("/grant")
            .arg("*S-1-5-32-545:(R)")
            .output()
            .expect("failed to spawn icacls");
        assert!(
            out.status.success(),
            "icacls /grant failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let bootstrap = BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://e/c.json\nsite = hq\nproject_id = p\n\
             credential = cred.json\ndevice_id = lobby-01\n\n[bootstrap]\nurl = https://app.example.com/\n",
        )
        .expect("valid ini");

        let supervisor = Supervisor::new(
            PathBuf::from("kiosk-main.exe"),
            config_dir,
            data_dir.clone(),
            Some(&bootstrap),
            None,
        );

        assert!(
            supervisor.telemetry.is_none(),
            "a bad credential DACL must skip building the GCL client"
        );
        assert!(
            data_dir.join(DEGRADED_FILE).exists(),
            "the refusal must leave the same degraded-start breadcrumb a missing credential does"
        );
    }

    /// JSON for a real, runtime-generated RSA keypair, in the shape
    /// `ServiceAccount::from_json` expects — reused by the breadcrumb-lifecycle
    /// tests above, which need `build_telemetry` to actually succeed.
    fn test_service_account_json() -> String {
        let private_pem = &*TEST_KEY_PEM;
        serde_json::json!({
            "private_key": private_pem,
            "client_email": "kiosk-logger@test-project.iam.gserviceaccount.com",
            "token_uri": "https://oauth2.googleapis.com/token",
        })
        .to_string()
    }

    #[test]
    fn a_missing_program_counts_as_a_failed_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = Supervisor::new(
            dir.path().join("no-such-program"),
            dir.path().to_path_buf(),
            dir.path().to_path_buf(),
            None,
            None,
        );
        assert_eq!(supervisor.run_main(false), NOT_STARTED);
    }

    #[cfg(unix)]
    #[test]
    fn a_child_killed_by_a_signal_reports_which_one() {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(exit_code_of(ExitStatus::from_raw(9)), 137);
        assert_eq!(exit_code_of(ExitStatus::from_raw(7 << 8)), 7);
    }

    /// `fields_for` shapes the enumerated payload the taxonomy expects.
    #[test]
    fn fields_for_carries_the_restart_triple_and_nothing_else() {
        let f = fields_for(&WatchdogEvent::Restart {
            code: 137,
            backoff_s: 8,
            cause: "hang",
        });
        assert_eq!(f["code"], Value::from(137));
        assert_eq!(f["backoff_s"], Value::from(8u64));
        assert_eq!(f["cause"], Value::from("hang"));
        assert_eq!(f.len(), 3);

        assert!(fields_for(&WatchdogEvent::SafeMode).is_empty());
    }
}
