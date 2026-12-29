# Windows Implementation Plan (2 of 6)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Windows gets one zip folder that runs after unpacking, a Google key that works with safe file permissions, and the app's own on-screen keyboard on touch.

**Architecture:** The key check also accepts the account the app runs as. `keyboard.js` gets a touch-only mode for Windows. The build workflow makes the zip, and a test on GitHub's Windows machine unpacks it, runs the optional setup script and starts the real kiosk.

**Tech Stack:** Rust (`windows` crate), plain JavaScript, Windows PowerShell 5.1, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-29-finish-design.md`

## Global Constraints

- The zip is unsigned; the README says so.
- The setup script is optional: the unpacked folder runs without it.
- The keyboard opens on touch only, never by a mouse click. Linux keeps opening it on every focus.
- Never print or log the key's contents.
- Checks before every commit as in plan 1.

## Review Focus

1. A field that has the focus already when it is touched: the keyboard opens (Task 2).
2. Typing `1.5` in a number field: the page gets 1.5, not 5 (Task 2).
3. The folder unpacked in a place where every account can write, like `C:\kiosk`: setup refuses and says where to put it (Task 3).
4. Setup run a second time, after an update or after adding a key: same result, settings untouched (Task 3).
5. A PC without the Visual C++ runtime: the programs start (Task 3, checked in the build).

---

### Task 1: The key check accepts the app's own account

**Files:** `crates/kiosk-core/src/acl.rs`, `crates/kiosk-main/src/credential_acl.rs`, `crates/kiosk-launcher/src/credential_acl.rs`, `crates/kiosk-launcher/Cargo.toml`

**Interfaces:** `kiosk_core::acl::is_read_owner_only(read_grantee_sids: &[String], owner_sid: &str, own_sid: &str) -> bool`; `fn own_sid() -> io::Result<String>` in both `credential_acl.rs` copies, added to the drift guard's list.

- [ ] Failing test in `acl.rs`: `the_account_the_app_runs_as_may_read` (owner Administrators, readers kiosk + SYSTEM, own = kiosk → true; own = another account → false). The existing tests get a third argument.
- [ ] Extend the Windows test on real permissions: owner = Administrators group, read for the current account and SYSTEM only → `Ok(true)`.
- [ ] Implement with `OpenProcessToken` + `GetTokenInformation(TokenUser)`.
- [ ] Checks pass. Commit `fix: accept a Google key that only the kiosk account and SYSTEM can read`.

### Task 2: The app's own keyboard on touch

**Files:** `crates/kiosk-main/src/{keyboard.js,inject.rs,main.rs}`, create `packaging/smoke/keyboard-test.html`, `.github/workflows/ci.yml`

**Interfaces:** `build_injection(cursor_autohide_seconds: u64, select_text: bool, touch_only_keyboard: bool) -> String`: the keyboard is always there, the last argument sets `touchOnly`.

- [ ] `keyboard-test.html` checks both modes with made-up pointer events and writes `PASS` or `FAIL`. It fails with the old script.
- [ ] New in `keyboard.js`: touch only; opens on a tap in a field that has the focus; Enter; decimals in number fields; numbers first in number and phone fields; opens on the half of the screen without the field; bigger keys; tells the system to keep its own keyboard closed (`inputMode = 'none'`).
- [ ] CI step: headless Chrome opens the page and finds `PASS`.
- [ ] Commit `feat: the app's own keyboard opens on touch on Windows`.

### Task 3: The zip folder

**Files:** create `packaging/windows/{setup.ps1,test-zip.ps1}`; modify `.github/workflows/build.yml`, `packaging/windows/{README,lockdown}.md`, `README.md`

**Interfaces:** artifact `kiosk-windows-zip-<sha>` with `kiosk-windows-x64.zip`: one folder `kiosk` with `kiosk-launcher.exe`, `kiosk-main.exe`, `kioskctl.exe`, `kiosk.ini`, `kiosk-config.json`, `kiosk-offline.mp4`, `KioskLauncher.xml`, `setup.ps1`, `README.md`, `lockdown.md`. `setup.ps1 -Account <name> [-NoAutoStart] [-Remove]`.

- [ ] `test-zip.ps1` on GitHub's Windows machine: programs don't need `VCRUNTIME140.dll`; unpack to `C:\Program Files\kiosk`; setup refuses outside `Program Files`; setup with a fake key: the task exists for the account, the key is readable by the account and `SYSTEM` only, the data folder by them and administrators; a second run gives the same; then the launcher opens a local test page, the log has `config.applied`, a broken `kiosk-config.json` gives `config.error` and no page request; `-Remove` deletes the task.
- [ ] Guides: how to install, update (only the `.exe` files), start at sign-in, turn off Windows' own touch keyboard, "Windows protected your PC" because the files are unsigned. The open point SEC-09 disappears.
- [ ] Commit `feat: Windows zip folder with an optional setup script`. Push, pull request, checks green, squash-merge.
