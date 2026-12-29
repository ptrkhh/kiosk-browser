# Local Settings Implementation Plan (1 of 6)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The kiosk reads its settings from `kiosk-config.json` next to `kiosk.ini`, needs no Google key, and no longer contains online settings or the Windows installer.

**Architecture:** `ConfigManager` becomes a plain loader over the file's bytes. A small timer replaces the download loop as the thing that retries the site. `Logger` gets an optional upload client: without one, entries stay in the local spool under its normal size limit.

**Tech Stack:** Rust workspace (`kiosk-core`, `kiosk-main`, `kiosk-launcher`, `kiosk-smoke`), bash smoke tests, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-29-finish-design.md`

The other five plans (Windows, Linux, video and long tests, Android, release) are written when their turn comes, because each builds on the code the one before leaves behind.

## Global Constraints

- Old `kiosk.ini` files keep working: `config_url`, `project_id`, `credential` and `allow_insecure_credential_permissions` are accepted; only `[bootstrap] url` is required.
- Old `kiosk-config.json` files keep working: `sig`, `device_id` and `network.config_poll_s` give the "unknown field" warning; `revision` stays as an optional label in the logs.
- `kiosk-core` makes no operating system calls.
- Never print or log the key's contents.
- Before every commit: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Windows: `cargo xwin clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`.

## Review Focus

1. `kiosk-config.json` saved by Notepad with a byte order mark: loads normally (Task 1).
2. A typo in `kiosk-config.json`: the safe page names the file and the line, instead of the kiosk running with default rules (Task 2).
3. The template's fake key still in place: the site shows and logs stay local (Task 4).
4. A device that ran for weeks without a key: the log folder stays under `spool_max_mb` (Task 4).
5. The launcher without a key after a crash: the dead app's logs stay on the disk (Task 4).

---

### Task 1: Load settings from the file's bytes

**Files:** Modify `crates/kiosk-core/src/config/{mod,schema,validate}.rs`, `crates/kiosk-core/src/error.rs`, `crates/kiosk-core/examples/kioskctl.rs`. Delete `config/{signature,store}.rs`.

**Interfaces — produces:**
- `ConfigManager::load(bootstrap: BootstrapConfig, device_id: String, local: Option<&[u8]>) -> Result<(ConfigManager, Vec<String>), ConfigError>`; the `Vec` holds warnings. `None` means no file: defaults plus `[bootstrap] url`.
- `ConfigManager::{home_url, current, revision, device_id, bootstrap}` unchanged. Gone: `Applied`, `Source`, `apply_fetched`, `boot`.

- [ ] Write the failing tests in `config/mod.rs`:
  - `no_file_uses_the_bootstrap_url`: `load(b, id, None)` gives `home_url() == bootstrap_url` and no warnings.
  - `a_file_sets_the_site`: `{"content":{"url":"https://a.test/{device_id}"}}` gives `https://a.test/lobby-01`.
  - `a_byte_order_mark_is_accepted`: the same bytes after `EF BB BF` load.
  - `a_typo_is_an_error_with_its_line`: `{"content":{` gives `Err` whose text contains `line 1`.
  - `an_out_of_range_value_is_an_error`: `{"content":{"zoom":9}}` gives `Err` whose text contains `content.zoom`.
  - `a_signed_file_from_an_old_kiosk_still_loads`: a document with `sig`, `device_id`, `revision: 7` and `network.config_poll_s` loads, `revision() == Some(7)`, and the warnings name `sig`, `device_id` and `network.config_poll_s`.
- [ ] Run `cargo test -p kiosk-core config::` and see them fail to compile.
- [ ] Implement `load`: strip the mark, parse, `validate`, `clamp_effective`, `identity_warnings`. Delete the two modules, their error variants, `Event::ConfigReverted`, and `keygen`/`sign`/`verify` in `kioskctl` (keep the PIN hash command). Drop the `ed25519` and canonical-JSON dependencies if nothing else uses them.
- [ ] Run `cargo test -p kiosk-core`: all pass. Commit `feat(core)!: read settings from a local file`.

### Task 2: Start from the local file and retry the site on a timer

**Files:** Modify `crates/kiosk-main/src/{boot,main,driver,effect,probe}.rs`, `crates/kiosk-core/src/app/state.rs`. Create `crates/kiosk-main/src/retry.rs`. Delete `crates/kiosk-main/src/fetch.rs`.

**Interfaces — produces:** `retry::run(home_url: String, every: Duration, tx: mpsc::Sender<AppEvent>, cancel: CancellationToken)`, sending `AppEvent::ConfigApplied { url }` each period; `retry::EVERY = Duration::from_secs(300)`.

- [ ] Write the failing tests:
  - `boot.rs` `the_folders_file_is_used`: `load` on a folder with both files gives `Ready` and the file's site.
  - `boot.rs` `a_broken_settings_file_shows_the_safe_page_and_names_the_file`: `RenderSafe` whose error contains `kiosk-config.json`.
  - `boot.rs` `a_leftover_last_good_file_is_ignored`: a `config-lastgood.json` in the data folder changes nothing.
  - `retry.rs` `the_site_is_retried_every_period` with a paused tokio clock: no event before the period, one after it, a second after two.
- [ ] Run `cargo test -p kiosk-main` and see them fail.
- [ ] Implement. Remove `adopt_local_config`, `Event::Reconnected`, `Effect::RefetchConfig`, `SafeLatchedSink`, `SafeModeLatch`, `hold_safe_after_credential_violation`, the violation channel and their tests: all of them served the download loop.
- [ ] Run the tests: pass. Commit `feat(main)!: start from kiosk-config.json, drop the download loop`.

### Task 3: Remove the live-update plumbing

**Files:** Modify `crates/kiosk-main/src/{main,nav,nav_policy,egress,pinpad,scheme_guard}.rs`, `Cargo.toml`.

**Interfaces — produces:** `NavPolicy` passed as `Arc<NavPolicy>`, the PIN hash as `Option<String>`. Gone: `SharedNavPolicy`, `SharedPin`, `PolicyUpdates`, `arc-swap`.

- [ ] Replace each `ArcSwap` load with the plain value; the Linux filter is compiled once. No behaviour changes, so the existing tests are the check.
- [ ] Run `cargo test --workspace` and the Windows clippy: clean. Commit `refactor(main): settings no longer change while the app runs`.

### Task 4: Make the Google key optional

**Files:** Modify `crates/kiosk-core/src/config/bootstrap.rs`, `crates/kiosk-core/src/logging/mod.rs`, `crates/kiosk-main/src/{telemetry,boot,main}.rs`, `crates/kiosk-launcher/src/{supervisor,main}.rs`.

**Interfaces — produces:**
- `BootstrapConfig { project_id: Option<String>, credential: Option<String>, site: String, .. }`; `site` defaults to `"kiosk"`; `config_url` is gone.
- `Logger::new(ctx, spool, client: Option<GclClient>, limiter, clock)`.
- `telemetry::service_account(bootstrap: &BootstrapConfig, config_dir: &Path) -> Result<Option<ServiceAccount>, String>` in `kiosk-main`, and the same function in the launcher's `supervisor.rs`. `Ok(None)`: no key configured. `Err(reason)`: a key that is missing, malformed or readable by others.

- [ ] Write the failing tests:
  - `bootstrap.rs` `only_the_url_is_required`: `[bootstrap]\nurl = https://a.test/` parses.
  - `logging/mod.rs` `without_a_client_entries_stay_on_disk`: log two events, `flush()` is `Ok`, both lines are still in the spool, `pending() == 2`.
  - `logging/mod.rs` `without_a_client_the_spool_stays_under_its_limit`: write past `max_mb` and check the folder's size.
  - `boot.rs` `a_kiosk_without_a_key_shows_the_site` and `a_kiosk_with_a_broken_key_shows_the_site`: both `Ready`.
  - `telemetry.rs` `a_key_that_others_can_read_is_not_used` (unix, mode 0644): `Err`; and `Ok(Some(_))` with `allow_insecure_credential_permissions = true`.
  - `supervisor.rs` `without_a_key_the_dead_apps_logs_stay_in_place`: after a simulated crash `spool/main` still exists and holds its lines.
- [ ] Run them and see them fail.
- [ ] Implement. On `Err(reason)` log one `config.warn { field: "kiosk.credential", reason }` locally. The launcher calls `set_aside` only when it has an upload thread. Remove `spool_boot_config_error`, `CREDENTIAL_PERMISSIONS_*` and the key's `RenderSafe` branch.
- [ ] Run the tests: pass. Commit `feat: run without a Google key and keep the logs on the device`.

### Task 5: Smoke tests, CI, installer and guides

**Files:** Modify `packaging/smoke/{run-smoke.sh,README.md}`, `packaging/smoke/fixtures/*`, `crates/kiosk-smoke/src/{lib,preflight}.rs`, `.github/workflows/{ci,build,endurance,release}.yml`, `dist-template/kiosk.ini`, `packaging/linux/kiosk.ini.example`, `README.md`, `packaging/windows/{README,lockdown}.md`, `packaging/linux/lockdown.md`. Create `dist-template/kiosk-config.json`. Delete `packaging/windows/{kiosk.wxs,kiosk.wixproj,bundle.wxs,bundle.wixproj,sign.ps1,install-task.ps1}`, `docs/testing/p1d2-signed-config-smoke.md`.

- [ ] `stage_config` copies the fixture to `kiosk-config.json` in the scenario's settings folder; the probe variants use `jq` without signing. Remove `KIOSKCTL_BIN`, `KIOSK_SIGNING_KEY_B64` and `KIOSK_CONFIG_PUBKEY_B64` everywhere, and the `smoke-key` jobs.
- [ ] `release.yml`: remove `windows-sign` and the public key gate, so that nothing refers to deleted files. Its final form comes with plan 6.
- [ ] Add a unit test that both files in `dist-template/` load through `ConfigManager::load`.
- [ ] Rewrite the guides for a local file: no signature, no login, no installer. Drop the README's "Settings file" limitation and the "Old settings" one.
- [ ] `grep -rnE 'PUBKEY|SIGNING_KEY|config_url|lastgood|\.wxs|sign\.ps1' --exclude-dir=docs .` finds only the ignored-setting handling.
- [ ] Push, open the pull request, wait for all checks, squash-merge.
