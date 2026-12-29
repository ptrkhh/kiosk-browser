# Finish 4: offline video, screen saver and long tests Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A real offline video, a screen saver with its own video, and long tests that run every night.

**Architecture:** The screen saver is one more state of the app's state machine, so Android gets the
same rules. It is shown by the page that already plays the offline video, with another file. The long
tests use the virtual PC of plan 3 and GitHub's Windows machine instead of runners that never existed.

**Tech Stack:** the existing crates, ffmpeg to make the videos, QEMU, PowerShell.

**Spec:** docs/superpowers/specs/2026-12-29-finish-design.md

## Global Constraints

- `display.screensaver_seconds` in `kiosk-config.json`: `0` (default) is off, else 10 to 86400. The shipped file says 300.
- `kiosk-screensaver.mp4` next to `kiosk.ini`; without it there is no screen saver.
- The first touch, click or key only ends it and opens the start page. It never reaches the site.
- With `clear_data_on_reset` the visitor's data is deleted before the video starts.
- Without a connection the offline video plays instead.
- Both videos: H.264, `yuv420p`, no sound, seamless loop, replaceable.

## Review Focus

- The connection drops and comes back during the screen saver: the site must not stay up for hours with nobody there.
- A staff member taps the corner while the screen saver plays: the PIN pad opens and stays.
- The idle reset and the screen saver are set to the same time: the data is deleted once and the video plays.
- The screen saver's file is missing or broken: no error page, and a touch still opens the site.
- `clear_data_on_reset` is off: the site is opened fresh after a touch, with the session kept.

### Task 1: the rules (`kiosk-core`)

**Files:** `crates/kiosk-core/src/app/state.rs`, `config/schema.rs`, `config/validate.rs`.

**Interfaces:** Produces `Event::ScreensaverDue`, `Event::Touched`, `Effect::ShowScreensaver`, `AppState::Screensaver`, `Display::screensaver_seconds: u64`.

- [ ] Tests for every rule above that the state machine decides, then the rules.

### Task 2: the app (`kiosk-main`)

**Files:** `idle.rs`, `effect.rs`, `main.rs`, `media.rs`, `bundled/offline.html`.

**Interfaces:** Consumes Task 1. Produces the command `wake`, called by the page on the first input.

- [ ] One timer loop for all systems; it reports a due screen saver every second, so that it comes back after a lost connection.
- [ ] The page plays the file it is told to and calls `wake` when a touch, click or key ends.

### Task 3: the videos

**Files:** `packaging/video/make-videos.sh`, `dist-template/kiosk-{offline,screensaver}.mp4`, `packaging/linux/build-deb.sh`, guides.

- [ ] Both videos play in Chromium and in the virtual PC, and loop without a visible jump.

### Task 4: the long tests

**Files:** `.github/workflows/endurance.yml`, `packaging/linux/test-vm.py`, `packaging/windows/test-memory.ps1`; delete `packaging/soak/`.

- [ ] Every night: all scenarios that need no real input device; two hours of offline video in the virtual PC (no error, no restart, memory stays level, the picture keeps moving); on Windows the memory limit and the nightly reload.
