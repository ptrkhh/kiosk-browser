//! Config-fetch task (spec §5, P1-D2a Task 3): the poll loop that periodically fetches the
//! remote config, feeds it through `ConfigManager::apply_fetched`, and reports the outcome —
//! either an at-level `AppEvent::ConfigApplied` or a telemetry-only rejection. Validation
//! itself (parse, signature, device binding, anti-rollback, schema/ranges) lives entirely in
//! kiosk-core; this module never reimplements it.
//!
//! Wired into `main.rs` (Task 6): `main` extracts the real `ConfigManager`/URL/`poll_s`
//! from a `Booted` and spawns [`run`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kiosk_core::app::state::Event as AppEvent;
use kiosk_core::config::bootstrap::BootstrapConfig;
use kiosk_core::config::ConfigManager;
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

use crate::credential_acl;
use crate::nav_policy::{NavPolicy, SharedNavPolicy};
use crate::pinpad::SharedPin;

/// The result of one fetch-and-apply attempt.
#[derive(Debug)]
pub enum FetchOutcome {
    Applied {
        home_url: String,
        revision: Option<i64>,
        warnings: Vec<String>,
    },
    /// The server still has the config already in use.
    Unchanged,
    Rejected(String),
    Unreachable,
}

/// Maps a fetched body (or a transport failure) onto a `FetchOutcome`. Pure: no I/O, so this
/// is host-tested directly against a real `ConfigManager` (no fake needed — kiosk-core's own
/// `apply_fetched` already has full coverage; this just checks the mapping).
///
/// A failed download passes through as [`fetch_bytes`] classified it.
pub fn apply(manager: &mut ConfigManager, body: Result<Vec<u8>, FetchOutcome>) -> FetchOutcome {
    match body {
        Err(failure) => failure,
        Ok(bytes) => match manager.apply_fetched(&bytes) {
            Ok(Some(applied)) => FetchOutcome::Applied {
                home_url: manager.home_url(),
                revision: applied.revision,
                warnings: applied.warnings,
            },
            Ok(None) => FetchOutcome::Unchanged,
            Err(e) => FetchOutcome::Rejected(e.to_string()),
        },
    }
}

/// Fetches the config body over HTTP. A transport failure (DNS, connect, timeout, cfg-10) is
/// `Unreachable`: the prober owns connectivity, not this task. A server that answers with an
/// error status is `Rejected` with that status, so the log names it instead of bad JSON.
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>, FetchOutcome> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10)) // cfg-10
        .build()
        .map_err(|_| FetchOutcome::Unreachable)?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|_| FetchOutcome::Unreachable)?;
    if !resp.status().is_success() {
        return Err(FetchOutcome::Rejected(format!(
            "config server answered HTTP {}",
            resp.status().as_u16()
        )));
    }
    let bytes = resp.bytes().await.map_err(|_| FetchOutcome::Unreachable)?;
    Ok(bytes.to_vec())
}

/// The exit PIN hash of the config in use (`None`: no exit gesture configured).
fn live_pin(manager: &ConfigManager) -> Option<String> {
    crate::gesture::effective_gesture(
        manager.current().input.exit_gesture.as_ref(),
        manager.bootstrap().exit_gesture.as_ref(),
    )
    .map(|g| g.pin_hash)
}

/// SEC-09 reload-gate decision. `[kiosk] allow_insecure_credential_permissions` skips it,
/// exactly as it skips the boot gate (`boot::load`) and the launcher gate — a bypass the
/// boot gate honours but this one does not would drop the kiosk to the safe page on the
/// first poll tick.
fn reload_gate_violated(bootstrap: &BootstrapConfig, credential_path: &Path) -> bool {
    !bootstrap.allow_insecure_credential_permissions
        && credential_acl::is_violation(credential_acl::credential_is_owner_only(credential_path))
}

/// Poll every `poll_s`, or immediately when `Effect::RefetchConfig` pinged `refetch`.
/// Emits `AppEvent::ConfigApplied{url}` AT LEVEL after every check, whatever its result: it is
/// the only thing that brings the site back after a failed load on a healthy network, and it
/// re-delivers a url the FSM dropped mid-retry. The FSM absorbs the repeats while `Online`.
// Over clippy's 7-arg threshold: the live nav policy and exit PIN plus the SEC-09 reload
// gate's credential path/violation channel. A struct wrapper would obscure
// the call site for what is still a flat, one-purpose parameter list.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    mut manager: ConfigManager,
    url: String,
    poll_s: u64,
    tx: mpsc::Sender<AppEvent>,
    telem: crate::telemetry::Telemetry,
    refetch: Arc<Notify>,
    cancel: CancellationToken,
    nav_policy: SharedNavPolicy,
    policy_updates: std::sync::mpsc::Sender<Arc<NavPolicy>>,
    credential_path: PathBuf,
    credential_violation_tx: mpsc::Sender<String>,
    exit_pin: SharedPin,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(poll_s.max(1)));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = interval.tick() => {}
            _ = refetch.notified() => {}
        }
        // SEC-09 reload gate: a cheap security-info read (never the credential's
        // own contents) on every poll tick — a DACL that went bad since boot must
        // stop this task from ever applying another fetched config. `try_send`
        // (capacity 1): the receiver only ever needs the FIRST report, and this
        // loop breaks right after, so there is at most one send per process life.
        if reload_gate_violated(manager.bootstrap(), &credential_path) {
            telem.config_error(crate::boot::CREDENTIAL_PERMISSIONS_REASON);
            let _ = credential_violation_tx
                .try_send(crate::boot::CREDENTIAL_PERMISSIONS_MESSAGE.to_string());
            break;
        }
        match apply(&mut manager, fetch_bytes(&url).await) {
            FetchOutcome::Applied {
                home_url,
                revision,
                warnings,
            } => {
                telem.set_level(&manager.current().logging.level);
                telem.config_applied(revision, &warnings);
                // Store the new policy BEFORE the FSM (and thus any navigation it
                // triggers) hears about the applied config — so a navigation kicked off
                // by this very apply is judged against the new allowlist, never the
                // stale one.
                let policy = Arc::new(NavPolicy::from_config(
                    &manager.current().content,
                    &home_url,
                ));
                nav_policy.store(policy.clone());
                let _ = policy_updates.send(policy);
                exit_pin.store(Arc::new(live_pin(&manager)));
            }
            FetchOutcome::Rejected(reason) => telem.config_error(&reason),
            // The prober owns connectivity; nothing to report for either.
            FetchOutcome::Unchanged | FetchOutcome::Unreachable => {}
        }
        let url = manager.home_url();
        let _ = tx.send(AppEvent::ConfigApplied { url }).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The only ini fixture that `BootstrapConfig::parse` actually accepts: the four
    /// `[kiosk]` fields it requires (`config_url`, `site`, `project_id`, `credential`) plus
    /// `[bootstrap] url`, plus an explicit `device_id`. The brief's own fixture (`[bootstrap]\nconfig_url=...\n
    /// bootstrap_url=...`) does not parse; this is Task 2's verified-working one.
    const VALID_INI: &str = "[kiosk]\n\
        config_url = https://cfg.test/c.json\n\
        device_id = test-device\n\
        site = s\n\
        project_id = p\n\
        credential = cred.json\n\
        \n\
        [bootstrap]\n\
        url = https://site.test/\n";

    fn manager() -> ConfigManager {
        manager_from(VALID_INI)
    }

    /// With the credential permission check off, so a test needs no protected file.
    fn unchecked_manager() -> ConfigManager {
        manager_from(&VALID_INI.replace(
            "credential = cred.json\n",
            "credential = cred.json\nallow_insecure_credential_permissions = true\n",
        ))
    }

    fn manager_from(ini: &str) -> ConfigManager {
        crate::boot::boot(ini, tempfile::tempdir().unwrap().path(), None)
            .unwrap()
            .manager
    }

    /// A missing credential fails the DACL read, which is a violation (fail closed) —
    /// unless the local MVP bypass is on, matching the boot gate.
    #[test]
    fn the_reload_gate_honours_the_credential_permission_bypass() {
        let missing = Path::new("/nonexistent/kiosk-credential.json");
        let secure = manager();
        assert!(reload_gate_violated(secure.bootstrap(), missing));

        let bypassed = unchecked_manager();
        assert!(!reload_gate_violated(bypassed.bootstrap(), missing));
    }

    #[test]
    fn a_transport_error_is_unreachable_not_a_rejection() {
        let mut m = manager();
        assert!(matches!(
            apply(&mut m, Err(FetchOutcome::Unreachable)),
            FetchOutcome::Unreachable
        ));
    }

    #[test]
    fn garbage_body_is_rejected_not_applied() {
        let mut m = manager();
        match apply(&mut m, Ok(b"not json".to_vec())) {
            FetchOutcome::Rejected(_) => {}
            other => panic!("expected Rejected, got {other:?}"),
        }
    }

    /// Answers every request with `response` until the test's runtime drops it.
    async fn serve(response: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/c.json", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 1024]).await;
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        url
    }

    /// The state machine leaves the offline video only when it hears `ConfigApplied` again,
    /// so a check that failed, for any reason, must send it too.
    #[tokio::test]
    async fn every_check_resends_the_home_url_whatever_its_result() {
        let garbage =
            serve("HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\noops").await;
        let refused = "http://127.0.0.1:1/c.json".to_string();
        for url in [garbage, refused] {
            let (tx, mut rx) = mpsc::channel(8);
            let cancel = CancellationToken::new();
            let policy = NavPolicy::from_config(&Default::default(), "https://site.test/");
            tokio::spawn(run(
                unchecked_manager(),
                url.clone(),
                1,
                tx,
                crate::telemetry::Telemetry::disabled(),
                Arc::new(Notify::new()),
                cancel.clone(),
                Arc::new(arc_swap::ArcSwap::from_pointee(policy)),
                std::sync::mpsc::channel().0,
                PathBuf::new(),
                mpsc::channel(1).0,
                Default::default(),
            ));
            for check in 0..2 {
                let event = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                    .await
                    .unwrap_or_else(|_| panic!("{url}: check {check} sent nothing"));
                assert_eq!(
                    event,
                    Some(AppEvent::ConfigApplied {
                        url: "https://site.test/".to_string()
                    })
                );
            }
            cancel.cancel();
        }
    }

    #[tokio::test]
    async fn an_http_error_status_is_reported_not_parsed_as_config() {
        let url =
            serve("HTTP/1.1 403 Forbidden\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
                .await;
        match fetch_bytes(&url).await {
            Err(FetchOutcome::Rejected(reason)) => assert!(reason.contains("403"), "{reason}"),
            other => panic!("expected a rejection naming the status, got {other:?}"),
        }
    }

    #[test]
    fn the_live_pin_follows_the_config_in_use() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(kiosk_core::config::store::LAST_GOOD_FILE),
            r#"{"revision":1,"input":{"exit_gesture":{"taps":5,"region":"top-left","pin_hash":"new-hash"}}}"#,
        )
        .unwrap();
        let ini = format!("{VALID_INI}\n[exit_gesture]\npin_hash = ini-hash\n");
        let with_remote = crate::boot::boot(&ini, dir.path(), None).unwrap().manager;
        assert_eq!(live_pin(&with_remote).as_deref(), Some("new-hash"));

        let empty = tempfile::tempdir().unwrap();
        let ini_only = crate::boot::boot(&ini, empty.path(), None).unwrap().manager;
        assert_eq!(live_pin(&ini_only).as_deref(), Some("ini-hash"));
    }
}
