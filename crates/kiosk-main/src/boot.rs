//! Boot wiring (spec §5): read `kiosk.ini` and `kiosk-config.json`, resolve device identity,
//! and derive the driver's `MachineConfig` + first `AppEvent`. Parsing, defaults and
//! validation all live in kiosk-core; this module never reimplements them.

use std::path::Path;

use kiosk_core::app::state::{Event as AppEvent, MachineConfig};
use kiosk_core::config::bootstrap::BootstrapConfig;
use kiosk_core::config::schema::Content;
use kiosk_core::config::ConfigManager;
use kiosk_core::error::ConfigError;
use kiosk_core::logging::auth::ServiceAccount;

use crate::credential_acl;

/// The stable `config.error` reason (spec §8/SEC-09) for a credential whose DACL
/// grants read to someone other than its owner/SYSTEM.
pub(crate) const CREDENTIAL_PERMISSIONS_REASON: &str = "credential_permissions";

/// The exact operator-facing message (spec §8/SEC-09) for a credential-permissions
/// violation, shown on `safe.html?err=`.
pub(crate) const CREDENTIAL_PERMISSIONS_MESSAGE: &str =
    "credential file permissions are not owner-only — refusing to load";

/// Map the effective remote `content` onto the FSM's static config (spec §3.3).
pub fn machine_config(content: &Content) -> MachineConfig {
    MachineConfig {
        idle_clear: content.clear_data_on_reset,
    }
}

/// A config that resolves a home url boots straight to it; otherwise the machine waits on
/// the video (rule 2). Home is present whenever `content.url` or `[bootstrap] url` is set,
/// which `ConfigManager::home_url()` already resolves.
pub fn boot_event(home_url: &str) -> AppEvent {
    AppEvent::ConfigApplied {
        url: home_url.to_string(),
    }
}

/// The outcome of a boot: the live `ConfigManager`, the FSM config derived from its current
/// content, the first event to feed the driver, and any warnings surfaced along the way
/// (spec §6 `config.applied`).
pub struct Booted {
    pub manager: ConfigManager,
    pub machine_cfg: MachineConfig,
    pub first_event: AppEvent,
    pub warnings: Vec<String>,
}

/// Config/credential load decision. Faults carry a default-backed boot so the normal
/// hardened window and safe-page path can still run without remote work.
pub enum BootOutcome {
    Ready(Booted),
    RenderSafe {
        booted: Booted,
        error: String,
        /// `Some(CREDENTIAL_PERMISSIONS_REASON)` iff this fault is the SEC-09
        /// credential-DACL violation — `None` for every other boot fault (bad
        /// `kiosk.ini`, missing/malformed credential JSON), which today has no
        /// stable reason code and is never spooled via telemetry.
        reason: Option<&'static str>,
    },
}

impl BootOutcome {
    pub fn into_parts(self) -> (Booted, Option<String>, Option<&'static str>) {
        match self {
            Self::Ready(booted) => (booted, None, None),
            Self::RenderSafe {
                booted,
                error,
                reason,
            } => (booted, Some(error), reason),
        }
    }
}

/// The kiosk's settings, next to `kiosk.ini`.
const SETTINGS_FILE: &str = "kiosk-config.json";

/// `settings`: the bytes of `kiosk-config.json`, if the folder has one. `machine_id` is used
/// when the ini leaves `device_id` empty.
pub fn boot(
    ini_text: &str,
    settings: Option<&[u8]>,
    machine_id: Option<&str>,
) -> Result<Booted, String> {
    let ini_error = |e: ConfigError| format!("kiosk.ini: {e}");
    let bootstrap = BootstrapConfig::parse(ini_text).map_err(ini_error)?;
    let device_id =
        kiosk_core::identity::effective_device_id(bootstrap.device_id.as_deref(), machine_id)
            .map_err(ini_error)?;
    let (manager, warnings) = ConfigManager::load(bootstrap, device_id, settings)
        .map_err(|e| format!("{SETTINGS_FILE}: {e}"))?;
    let machine_cfg = machine_config(&manager.current().content);
    let first_event = boot_event(&manager.home_url());
    Ok(Booted {
        manager,
        machine_cfg,
        first_event,
        warnings,
    })
}

fn read_and_boot(ini_path: &Path, machine_id: Option<&str>) -> Result<Booted, String> {
    let unreadable = |path: &Path, e| format!("cannot read {} ({e})", path.display());
    let ini = std::fs::read_to_string(ini_path).map_err(|e| unreadable(ini_path, e))?;
    let settings_path = ini_path.with_file_name(SETTINGS_FILE);
    let settings = match std::fs::read(&settings_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(unreadable(&settings_path, e)),
    };
    boot(&ini, settings.as_deref(), machine_id)
}

/// Load boot config and credential without letting either fault abort the process.
pub fn load(ini_path: &Path, machine_id: Option<&str>) -> BootOutcome {
    let booted = match read_and_boot(ini_path, machine_id) {
        Ok(booted) => booted,
        Err(error) => {
            return BootOutcome::RenderSafe {
                booted: safe_boot(machine_id),
                error: format!("kiosk-main: {error}"),
                reason: None,
            }
        }
    };

    let credential_path = ini_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(&booted.manager.bootstrap().credential);
    let allow_insecure_credential_permissions = booted
        .manager
        .bootstrap()
        .allow_insecure_credential_permissions;

    if allow_insecure_credential_permissions {
        eprintln!(
            "kiosk-main: WARNING: credential ACL check bypassed by allow_insecure_credential_permissions"
        );
    }

    // SEC-09 boot gate (FIX 4, final review): check the DACL BEFORE ever reading
    // the credential's contents — never read-then-parse-then-check. Mirrors
    // kiosk-launcher's `sink::build_telemetry`, which has always ordered it this
    // way ("verify the DACL before ever reading the credential's contents").
    // Reading/parsing first meant a credential that was BOTH a bad DACL AND
    // malformed JSON reported the generic "cannot parse" with `reason: None` —
    // no `config.error{credential_permissions}` was ever spooled, so an operator
    // who fixed the JSON and rebooted would only THEN discover the ACL problem,
    // one reboot later than necessary. `Ok(false)`/`Err` (fail closed — a
    // missing file included, since `credential_is_owner_only` itself fails to
    // read a nonexistent path's security info) is a violation; only `Ok(true)`
    // proceeds to read and parse unless the explicit local MVP bypass above is
    // enabled.
    if !allow_insecure_credential_permissions
        && credential_acl::is_violation(credential_acl::credential_is_owner_only(&credential_path))
    {
        return BootOutcome::RenderSafe {
            booted,
            error: CREDENTIAL_PERMISSIONS_MESSAGE.to_string(),
            reason: Some(CREDENTIAL_PERMISSIONS_REASON),
        };
    }

    let credential = std::fs::read_to_string(&credential_path)
        .map_err(|e| format!("cannot read {} ({e})", credential_path.display()))
        .and_then(|json| {
            ServiceAccount::from_json(&json)
                .map(|_| ())
                .map_err(|e| format!("cannot parse {} ({e})", credential_path.display()))
        });

    match credential {
        Ok(()) => BootOutcome::Ready(booted),
        Err(error) => BootOutcome::RenderSafe {
            booted,
            error: format!("kiosk-main: {error}"),
            reason: None,
        },
    }
}

fn safe_boot(machine_id: Option<&str>) -> Booted {
    let device_id = machine_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.chars().any(|c| matches!(c, '\r' | '\n')))
        .unwrap_or("unknown");
    let ini = format!(
        "[kiosk]\nconfig_url = https://invalid/\ndevice_id = {device_id}\nsite = safe\nproject_id = safe\ncredential = missing\n\n[bootstrap]\nurl = {APP_SAFE_URL}\n"
    );
    boot(&ini, None, None).expect("built-in safe config is valid")
}

const APP_SAFE_URL: &str = "http://tauri.localhost/safe.html";

#[cfg(test)]
mod tests {
    use super::*;
    use kiosk_core::config::schema::Content;

    fn valid_ini() -> &'static str {
        "[kiosk]\nconfig_url = https://cfg.test/c.json\ndevice_id = test-device\nsite = s\nproject_id = p\ncredential = cred.json\n\n[bootstrap]\nurl = https://site.test/\n"
    }

    fn assert_render_safe(outcome: BootOutcome, error_fragment: &str) {
        match outcome {
            BootOutcome::RenderSafe { error, .. } => assert!(
                error.contains(error_fragment),
                "expected {error_fragment:?} in {error:?}"
            ),
            BootOutcome::Ready(_) => panic!("load fault must render safe"),
        }
    }

    #[test]
    fn machine_config_maps_the_clear_flag() {
        for clear_data_on_reset in [true, false] {
            let content = Content {
                clear_data_on_reset,
                ..Content::default()
            };
            assert_eq!(machine_config(&content).idle_clear, clear_data_on_reset);
        }
    }

    #[test]
    fn boot_event_navigates_when_home_is_present() {
        assert_eq!(
            boot_event("https://h/"),
            AppEvent::ConfigApplied {
                url: "https://h/".into()
            }
        );
    }

    #[test]
    fn a_boot_without_a_settings_file_opens_the_bootstrap_url() {
        // A genuinely minimal-but-valid kiosk.ini: BootstrapConfig::parse requires
        // kiosk.config_url/site/project_id/credential and bootstrap.url.
        let ini = "[kiosk]\nconfig_url = https://cfg.test/c.json\n\
                   device_id = test-device\nsite = s\nproject_id = p\n\
                   credential = cred.json\n\n\
                   [bootstrap]\nurl = https://site.test/\n";
        let booted = boot(ini, None, None).expect("boot ok");
        match booted.first_event {
            AppEvent::ConfigApplied { url } => assert_eq!(url, "https://site.test/"),
            other => panic!("expected ConfigApplied, got {other:?}"),
        }
    }

    /// Both shipped sample configs leave `device_id` empty.
    #[test]
    fn an_empty_device_id_falls_back_to_the_machine_id() {
        let ini = valid_ini().replace("device_id = test-device", "device_id =");
        let booted = boot(&ini, None, Some("machine-1")).expect("boot ok");
        assert_eq!(booted.manager.device_id(), "machine-1");
        assert!(boot(&ini, None, None).is_err(), "no id at all");
    }

    /// `kiosk.ini` + a usable key in a folder, with `settings` as its `kiosk-config.json`.
    fn load_with_settings(settings: &[u8]) -> BootOutcome {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, valid_credential_json()).unwrap();
        #[cfg(windows)]
        force_owner_only_acl(&cred_path);
        #[cfg(unix)]
        force_owner_only_mode(&cred_path);
        std::fs::write(dir.path().join("kiosk-config.json"), settings).unwrap();
        load(&ini_path, None)
    }

    #[test]
    fn the_folders_file_is_used() {
        match load_with_settings(br#"{"content":{"url":"https://file.test/"}}"#) {
            BootOutcome::Ready(booted) => {
                assert_eq!(booted.manager.home_url(), "https://file.test/")
            }
            BootOutcome::RenderSafe { error, .. } => panic!("{error}"),
        }
    }

    #[test]
    fn a_broken_settings_file_shows_the_safe_page_and_names_the_file() {
        let outcome = load_with_settings(b"{\"content\":{");
        assert_render_safe(outcome, "kiosk-config.json");
    }

    #[test]
    fn a_wrong_value_shows_the_safe_page_and_names_the_setting() {
        assert_render_safe(
            load_with_settings(br#"{"content":{"zoom":9}}"#),
            "content.zoom",
        );
    }

    #[test]
    fn corrupt_config_load_returns_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, "not ini").unwrap();

        match load(&ini_path, Some("machine-01")) {
            BootOutcome::RenderSafe { booted, error, .. } => {
                assert_eq!(booted.manager.device_id(), "machine-01");
                assert!(error.contains("kiosk.ini: "), "{error}");
            }
            BootOutcome::Ready(_) => panic!("config fault must render safe"),
        }
    }

    #[test]
    fn missing_config_load_returns_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        assert_render_safe(load(&dir.path().join("kiosk.ini"), None), "cannot read");
    }

    /// Non-Windows only (Task 3, SEC-09): `credential_is_owner_only`'s Unix arm
    /// reads the file's mode bits via `fs::metadata`, which fails on a missing
    /// path exactly like Windows' `GetNamedSecurityInfoW` does — so a missing
    /// credential now hits the SAME SEC-09 gate as Windows, reported via
    /// `credential_permissions`, not the generic "cannot read" a stub that always
    /// returned `Ok(true)` used to reach. Mirrors
    /// `missing_credential_load_returns_render_safe_via_the_dacl_gate` below,
    /// which is the pre-existing Windows counterpart of this same scenario.
    #[cfg(not(windows))]
    #[test]
    fn missing_credential_load_returns_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        match load(&ini_path, None) {
            BootOutcome::RenderSafe { error, reason, .. } => {
                assert_eq!(reason, Some(CREDENTIAL_PERMISSIONS_REASON));
                assert_eq!(error, CREDENTIAL_PERMISSIONS_MESSAGE);
            }
            BootOutcome::Ready(_) => panic!("a missing credential must render safe"),
        }
    }

    /// FIX 4 (SEC-09 final review): on Windows, `is_violation` now runs BEFORE
    /// `read_to_string` — a missing file makes `credential_is_owner_only` itself
    /// fail (`GetNamedSecurityInfoW` cannot read the security info of a path that
    /// does not exist), which is a violation exactly like a bad DACL, so a missing
    /// credential now surfaces via the SAME `credential_permissions` gate as a
    /// widened DACL — matching `kiosk-launcher`'s `build_telemetry`, which has
    /// always ordered it this way. Not a regression: fail-closed already treated
    /// `Err` as a violation; this only changes WHICH generic-vs-specific message
    /// reaches the operator for this one case.
    #[cfg(windows)]
    #[test]
    fn missing_credential_load_returns_render_safe_via_the_dacl_gate() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        // No cred.json written — the file the ini names never exists.
        match load(&ini_path, None) {
            BootOutcome::RenderSafe { error, reason, .. } => {
                assert_eq!(reason, Some(CREDENTIAL_PERMISSIONS_REASON));
                assert_eq!(error, CREDENTIAL_PERMISSIONS_MESSAGE);
            }
            BootOutcome::Ready(_) => panic!("a missing credential must render safe"),
        }
    }

    /// Non-Windows only: the mode gate must be cleared FIRST (a fresh temp file's
    /// umask-dependent mode is not owner-only — see `force_owner_only_mode`'s doc)
    /// or this would report `credential_permissions` instead, for the wrong
    /// reason — mirrors `malformed_credential_with_an_owner_only_dacl_load_returns_render_safe`
    /// below, which does the same thing for Windows' DACL.
    #[cfg(not(windows))]
    #[test]
    fn malformed_credential_load_returns_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, "{}").unwrap();
        force_owner_only_mode(&cred_path);
        assert_render_safe(load(&ini_path, None), "cannot parse");
    }

    /// FIX 4 (SEC-09 final review): the Windows counterpart of
    /// `malformed_credential_load_returns_render_safe` above — the DACL gate now
    /// runs FIRST, so this forces an owner-only ACL (mirroring
    /// `valid_credential_load_is_ready_not_render_safe`) so the malformed-JSON
    /// path underneath the gate is what's actually under test, not an accidental
    /// DACL violation from the temp file's default inherited ACL.
    #[cfg(windows)]
    #[test]
    fn malformed_credential_with_an_owner_only_dacl_load_returns_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, "{}").unwrap();
        force_owner_only_acl(&cred_path);
        assert_render_safe(load(&ini_path, None), "cannot parse");
    }

    /// FIX 4 (SEC-09 final review): the case the review specifically flagged — a
    /// credential that is BOTH a bad DACL AND malformed JSON. Before this fix,
    /// read-then-parse ran first and this reported the generic "cannot parse"
    /// with `reason: None`, so no `config.error{credential_permissions}` was ever
    /// spooled and an operator who fixed the JSON alone would only discover the
    /// ACL problem on the NEXT reboot. After the reorder, the DACL gate — checked
    /// before the file is ever read — wins, reporting `credential_permissions`
    /// even though the JSON underneath is also broken.
    #[cfg(windows)]
    #[test]
    fn a_bad_dacl_and_malformed_json_load_reports_credential_permissions_not_cannot_parse() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        // Malformed: "{}" fails `ServiceAccount::from_json` (missing required
        // fields) exactly like `malformed_credential_load_returns_render_safe`.
        std::fs::write(&cred_path, "{}").unwrap();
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

        match load(&ini_path, None) {
            BootOutcome::RenderSafe { error, reason, .. } => {
                assert_eq!(
                    reason,
                    Some(CREDENTIAL_PERMISSIONS_REASON),
                    "the DACL violation must win over the JSON also being malformed"
                );
                assert_eq!(error, CREDENTIAL_PERMISSIONS_MESSAGE);
            }
            BootOutcome::Ready(_) => {
                panic!("a bad-DACL, malformed-JSON credential must render safe")
            }
        }
    }

    /// A syntactically valid service-account JSON (no PEM validation — see
    /// `ServiceAccount::from_json`, which only checks the three fields are
    /// non-empty) — good enough to clear the boot gate's JSON-validity check so
    /// the DACL check underneath it is what's actually under test below.
    fn valid_credential_json() -> &'static str {
        r#"{"private_key":"x","client_email":"a@b","token_uri":"https://oauth2.googleapis.com/token"}"#
    }

    /// Forces `path` to an owner-only DACL (current user only), mirroring
    /// `credential_acl::tests::credential_is_owner_only_reflects_real_dacl`'s
    /// fixture setup: a freshly created temp file's inherited ACL is NOT
    /// owner-only on a typical dev/CI host (e.g. an inherited `BUILTIN\
    /// Administrators` ACE distinct from the owner SID), so tests that need a
    /// genuinely-trusted credential must force it rather than assume it.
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

    /// Unix twin of `force_owner_only_acl`: forces `path` to mode `0o600`. A
    /// freshly created temp file's mode depends on the process umask (this
    /// container's is `0022`, i.e. mode `0o644` — group- and world-readable), so
    /// tests that need a genuinely-trusted credential must force it rather than
    /// assume it (Task 3, SEC-09 — `credential_acl::credential_is_owner_only` now
    /// really reads the mode bits instead of stubbing `Ok(true)`).
    #[cfg(unix)]
    fn force_owner_only_mode(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod 0600 fixture credential");
    }

    /// Non-Windows coverage for the MVP escape hatch: a valid credential with
    /// group/world-readable mode is accepted only when the local config opts
    /// into bypassing the permission check.
    #[cfg(unix)]
    #[test]
    fn insecure_permission_bypass_allows_a_bad_mode_when_enabled() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        let ini = valid_ini().replace(
            "credential = cred.json",
            "credential = cred.json\nallow_insecure_credential_permissions = true",
        );
        std::fs::write(&ini_path, ini).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, valid_credential_json()).unwrap();
        std::fs::set_permissions(&cred_path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 0644 fixture credential");

        match load(&ini_path, None) {
            BootOutcome::Ready(_) => {}
            BootOutcome::RenderSafe { error, .. } => {
                panic!("explicit permission bypass must allow a valid credential: {error:?}")
            }
        }
    }

    /// The SEC-09 boot gate must not fire on a normal, valid boot — a real
    /// owner-only mode on Unix and a real Windows owner-only ACL both take this
    /// same `Ready` path (both forced here, since neither a fresh temp file's
    /// umask-dependent mode nor its inherited ACL is guaranteed owner-only).
    #[test]
    fn valid_credential_load_is_ready_not_render_safe() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, valid_credential_json()).unwrap();
        // A fresh temp file's inherited ACL/umask-dependent mode is not guaranteed
        // owner-only on either platform (see `force_owner_only_acl`/
        // `force_owner_only_mode`'s docs) — force it so this test genuinely
        // exercises the non-violation path, not an accident of the host's default.
        #[cfg(windows)]
        force_owner_only_acl(&cred_path);
        #[cfg(unix)]
        force_owner_only_mode(&cred_path);
        match load(&ini_path, None) {
            BootOutcome::Ready(_) => {}
            BootOutcome::RenderSafe { error, .. } => {
                panic!("a valid ini + valid credential must boot Ready, got {error:?}")
            }
        }
    }

    /// Windows-host: a credential whose DACL grants read to `BUILTIN\Users` (a
    /// non-owner principal) must render safe with the distinct
    /// `credential_permissions` reason — never the generic "cannot read"/"cannot
    /// parse" messages the pre-existing content-validation faults above use.
    #[cfg(windows)]
    #[test]
    fn bad_credential_dacl_load_returns_render_safe_with_credential_permissions_reason() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, valid_ini()).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, valid_credential_json()).unwrap();
        force_owner_only_acl(&cred_path);

        // Widen the DACL: BUILTIN\Users (well-known SID, locale-independent) gets
        // read — a violation per kiosk-core's `acl::is_read_owner_only`.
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

        match load(&ini_path, None) {
            BootOutcome::RenderSafe { error, reason, .. } => {
                assert_eq!(reason, Some(CREDENTIAL_PERMISSIONS_REASON));
                assert_eq!(error, CREDENTIAL_PERMISSIONS_MESSAGE);
            }
            BootOutcome::Ready(_) => panic!("a bad credential DACL must render safe"),
        }
    }

    /// Windows-host: the explicit local MVP bypass skips only the DACL gate;
    /// the same widened DACL and valid JSON must continue through to `Ready`.
    #[cfg(windows)]
    #[test]
    fn bad_credential_dacl_load_is_allowed_when_bypass_is_enabled() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        let ini = valid_ini().replace(
            "credential = cred.json",
            "credential = cred.json\nallow_insecure_credential_permissions = true",
        );
        std::fs::write(&ini_path, ini).unwrap();
        let cred_path = dir.path().join("cred.json");
        std::fs::write(&cred_path, valid_credential_json()).unwrap();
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

        match load(&ini_path, None) {
            BootOutcome::Ready(_) => {}
            BootOutcome::RenderSafe { error, .. } => {
                panic!("explicit permission bypass must allow a valid credential: {error:?}")
            }
        }
    }
}
