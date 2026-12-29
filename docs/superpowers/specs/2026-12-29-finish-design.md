# Finishing the kiosk: design

Approved by the owner on 2026-12-29. Where this differs from
`2026-07-05-kiosk-browser-design.md`, this document wins.

**Why:** the owner's kiosks already run from a folder with a local settings file. The app was
designed around signed online settings, an installer and a mandatory Google key, which they do
not use, and it has no Android version, which they need.

## Goals

- Windows: a zip folder that runs in place.
- Linux: a package for Ubuntu 24.04 and 26.04 on x86-64 PCs.
- Android: tablets with Android 10 or newer.
- One published pre-release, 0.2.0, with a checklist for real devices.

**Not goals:** online settings, automatic undo of settings, an installer, code signing on Windows,
auto-update, remote commands, gradual rollout, playlists, screen schedules, dashboards, Debian.

**Failures even if it works:** a kiosk that shows an error page because of logging; a visitor who
gets out of the app through something the app itself opened; a lost Android signing key.

## Decided by the owner

| Topic | Decision |
|---|---|
| Settings | `kiosk-config.json` in the kiosk's own folder. No signature. |
| Unused parts | Remove signed online settings and the Windows installer. |
| Google Cloud logs | Optional. Without a key the site shows normally and logs stay on the device. |
| Key storage | A plain file is accepted, with an encrypted disk and one write-only key per device. |
| Typing on Windows | The app's own on-screen keyboard, opened by touch only, never by a mouse. |
| Offline video | A calm silent loop with "We'll be right back". Replaceable. |
| Screen saver (asked for on 2026-12-29, during the work) | A video of its own, not the offline one, after a time set in the local settings. |
| Windows signing | None. The rule that blocks unsigned releases goes. |
| Linux | Ubuntu 24.04 and 26.04. |
| Android setup | A USB script and a QR code. |
| Android without the full lock | Run with the weak lock (screen pinning). |
| Android signing key | Created here, kept outside the repo and as a GitHub secret. |
| Limits of the OS | Count as done, and are listed in the README. |
| GitHub | Squash-merge when all checks pass; publish 0.2.0 as a pre-release. |

## Calls the owner saw and did not object to

- A settings change takes effect after a restart of the app.
- If other users can read the Google key, the site still shows and the key is not used.
- The zip has an optional script for auto-start at sign-in and for locking the key file.
- Android uses the tablet's own keyboard.
- The QR code holds the settings and the Wi-Fi password, so it is a secret. The Google key does
  not fit: tablets set up by QR code log on the device only, unless the key is added by USB.
- Android updates by USB, or by opening the new file after a staff exit.
- After a restart, the weak lock may need a tap on Android's own confirmation.
- **Screen saver** (told to the owner on 2026-12-29): `kiosk-screensaver.mp4` in the kiosk's
  folder plays after `display.screensaver_seconds` without input; `0`, the default, or no file
  means no screen saver, and the shipped `kiosk-config.json` says 300. The first touch, click or
  key only ends it and opens the start page; it never reaches the site. With
  `clear_data_on_reset`, the visitor's data is deleted first. Without a connection the offline
  video plays instead. Windows, Linux and Android.

## Android: approaches

- **A, chosen: a small Kotlin app around `kiosk-core`.** Kotlin owns the web view, the lock and
  start at boot. `kiosk-core` decides everything it decides on the desktop: settings, allowed
  addresses, the state machine, the PIN and its lockout, logs. A thin JNI crate connects them.
  `kiosk-core` already builds for `aarch64-linux-android`.
- **B: the Tauri app, as first designed.** Its Android web view client reports neither failed
  pages nor most requests to the app, so blocking and the offline screen need a patched Tauri.

## Constraints

- `kiosk-core` stays free of operating system calls. The JNI code is a crate of its own.
- Old `kiosk.ini` files keep working: settings that are gone are ignored, not refused.
- A visitor's session is cleared before the next one starts, on Android too.
- No secret in the repo, in a log or in a release. Not the QR code either.

## Left to the builder

Module layout, the JNI surface, how the QR code is generated, how the long tests run on GitHub.
Anything unexpected: choose what fits the decisions above best and list it for the owner.
