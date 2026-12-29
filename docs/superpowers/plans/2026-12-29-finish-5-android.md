# Finish 5: Android Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** An APK that turns a tablet with Android 10 or newer into the same kiosk, set up by USB or QR code.

**Architecture:** The parts of the desktop app that know nothing of Tauri move to a crate `kiosk-runtime`:
starting from the settings, the state machine's driver, the timers, the connection check, the logs, the
PIN with its lockout and the navigation rules. `kiosk-android` is a thin JNI layer over it. A small
Kotlin app without other libraries than `androidx.webkit` and `androidx.core` owns the web view, the two videos, the PIN
pad, the lock and the setup. The site's web view gets no bridge into the app at all.

**Tech Stack:** Rust (`jni`), Kotlin, Gradle as in the owner's other app, Android's emulator on GitHub.

**Spec:** docs/superpowers/specs/2026-12-29-finish-design.md

## Global Constraints

- `applicationId = "io.github.ptrkhh.kiosk"`, minSdk 29 (Android 10), targetSdk 37. ABIs `arm64-v8a`, `armeabi-v7a`, `x86_64`.
- The same two settings files as on the desktop, the same names for the videos and the key.
- Settings, key and logs live in the app's private folder. Setup writes the first two and reads the last through a content provider that only `adb` may use.
- Signing key outside the repo; without it the release APK gets a throwaway key and the build still works.
- No secret in the repo, in a log or in a release. The QR code is one.

## Review Focus

- A tablet without the full lock whose user declines screen pinning: the kiosk works and asks again.
- The web view's own process is killed by Android for lack of memory: the site comes back.
- The last visitor's cookies, storage, IndexedDB, service worker and cache after an idle reset: gone.
- A link, a download, a file picker, a long press or a print command in the site: no other app opens.
- The app is updated or the tablet restarts: the kiosk comes back by itself, locked.

### Task 1: `kiosk-runtime`

**Files:** Move `boot, driver, idle, maintenance, nav_policy, probe, retry, telemetry` and the PIN logic from `crates/kiosk-main/src` to `crates/kiosk-runtime/src`.

**Interfaces:** Produces the same modules under `kiosk_runtime::`; `idle::run(reset, screensaver, idle_secs: fn() -> u64, tx, cancel)`; `pinpad::PinPadState::attempt(&self, pin, now) -> PinResult`.

- [ ] Only moves; every existing test passes unchanged in its new place.

### Task 2: `kiosk-android` (JNI)

**Files:** Create `crates/kiosk-android/{Cargo.toml,src/lib.rs}`.

**Interfaces:** Produces for Kotlin's `object Core`: `start(settings, data, deviceId, screen): String` (JSON of what the screen needs), `event(name)`, `tap(x, y, width, height): Boolean`, `allowed(url, mainFrame): Boolean`, `verifyPin(pin): String`, `log(kind, detail)`, `stop()`. Calls `Screen.show(name, url)`.

- [ ] Host tests of everything below the JNI layer: start with good, broken and missing settings; a blocked address is logged once per page; PIN results.

### Task 3: the app

**Files:** `android/` with `MainActivity`, `Core`, `Lock`, `AdminReceiver`, `Setup`, manifest.

- [ ] Site, blocking of all requests, permissions, dialogs, downloads, new windows, crashed and hung pages.
- [ ] Offline video, screen saver, idle reset with deleted data, staff exit, safe page after repeated crashes.
- [ ] Full lock as device owner, weak lock by screen pinning, start after a restart.

### Task 4: setup

**Files:** `android/setup/setup-usb.ps1`, `setup-usb.sh`, `make-qr.html`, `android/README.md`.

- [ ] USB: install, full lock if the tablet allows it, settings, start. QR: a page that runs offline and makes the code.

### Task 5: tests and signing

**Files:** `android/test/test-tablet.py`, `.github/workflows/build.yml`.

- [ ] On simulated Android 10, 14, 15 and 16, with the full and the weak lock and the USB script's own steps: every rule above that can be seen from outside. The QR code cannot be scanned there: that is for a real tablet.
- [ ] Create the signing key outside the repo and store it as GitHub secrets. Release builds are signed.
