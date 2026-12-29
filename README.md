# kiosk — universal kiosk browser

A locked-down, single-URL kiosk browser (Rust + Tauri 2 / WebView2) for unattended
displays. Spec of record: [`docs/superpowers/specs/2026-07-05-kiosk-browser-design.md`](docs/superpowers/specs/2026-07-05-kiosk-browser-design.md).

> **Status: not finished yet, and not run on a real kiosk since 2026-12-29.** The Windows and
> Linux apps are built and tested automatically. The Android app is being built. What the app
> will not do, on purpose, is under [Known limitations](#known-limitations).

### What it does

- **Settings** — one file next to the app, `kiosk.ini`. No server and no account needed. With a wrong value in it the kiosk shows a page with the error instead of the site; a misspelled name only gives a warning in the log.
- **Logs** — kept on the device, and sent to Google Cloud Logging if you add a key.
- **Connectivity + navigation** — damped online/offline prober, default-deny URLPattern allowlist + scheme guard (`nav::decide`). A video plays while the site cannot be reached.
- **Webview hardening (§7)** — context-menu/devtools/zoom/pinch/autofill off, script-dialog + permission policy, egress containment (subresource allowlist), document-start injection, shortcut blocking, renderer crash/hang recovery.
- **Native input (§3.5)** — idle-session reset with an async **profile-clear privacy gate**, tap + technician-chord exit gesture, **argon2id PIN pad** (exit code 86) with persisted lockout.
- **Supervision** — `kiosk-main` checks itself and ends when it hangs; the `kiosk-launcher` watchdog starts it again: backoff, **safe mode + escalation**, Job-Object kill-on-close, single-instance mutex.
- **Lifecycle** — `--safe` page, DST-safe nightly reload.

All subsystems host-tested where pure (600+ tests across the crates). The Windows layers were smoke-tested on a real device against real GCP, but the changes since 2026-12-29 (the app's own hang check, one offline screen) have not run on one yet. Design of record: the spec linked above; per-phase specs/plans live under [`docs/superpowers/`](docs/superpowers/).

## Workspace layout (spec §4)

| Crate | Role |
|---|---|
| `kiosk-core` | platform-agnostic library (config, telemetry, …); host-testable; never depends on Tauri or any per-OS API |
| `kiosk-runtime` | what every app shares above `kiosk-core`: timers, connection check, sending logs, idle time, PIN lockout |
| `kiosk-main` | the Tauri 2 app — the fullscreen kiosk window; it checks itself and ends when it hangs, so a device must start `kiosk-launcher` |
| `kiosk-launcher` | the watchdog — starts `kiosk-main` and starts it again when it ends (backoff, safe mode, Job-Object kill-on-close, single-instance mutex) |
| `kiosk-android` | the same for Android, as a library for the small Kotlin app in [`android/`](android) |

## Build & run

```bash
cargo build --workspace
cargo run -p kiosk-main -- --config <dir>   # <dir>: a copy of dist-template/
cargo run -p kiosk-main -- --windowed       # dev: decorated 1280×800
cargo run -p kiosk-main -- --safe           # bundled safe page (device id + last error), no remote
cargo test --workspace
```

Lint gates (CI + before every commit): `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

**Windows deployment target: x64 (Intel/AMD, `x86_64-pc-windows-msvc`) only** — aarch64
Windows is not a target. The section below is a build tip for developers whose *workstation*
is ARM64; the output is still an x64 binary.

### Building on an ARM64 Windows host

There is **no native ARM64 MSVC toolchain** on some ARM64 dev boxes (the VS installer ships
ARM64→x64/x86 cross tools but not the native `Hostarm64/arm64` compiler/linker), and
VS 2026's `vswhere` may not expose the install to `rustc`'s auto-detection. If `cargo`
fails at the linker with `link: extra operand … Try 'link --help'` (Git Bash's coreutils
`link` shadowing MSVC), build the **x86_64 toolchain under x64 emulation** from inside a VS
dev environment:

```bash
rustup toolchain install stable-x86_64-pc-windows-msvc --force-non-host
# then run cargo from an "ARM64 → x64" VS dev prompt (vcvarsarm64_amd64.bat) so link.exe
# resolves to the MSVC x64 linker, e.g.:
cargo +stable-x86_64-pc-windows-msvc build -p kiosk-main
```

The resulting x64 binary runs under emulation; WebView2 and the Win32 input hooks behave
identically (the P0 gate below was validated this way).

## Settings

Everything is in one file, **`kiosk.ini`**. Copy it from [`dist-template/`](dist-template). On
Windows it stays next to the programs, on Linux it goes in `/etc/kiosk`, and on Android
[the set-up](android/README.md) copies it into the app. It is read once, when the app starts, so
restart the kiosk after a change.

Each line is `name = value`, and a `;` in front switches the line off. The order does not matter.
Only `url` is required:

```ini
url = https://example.com/
idle_reset_seconds = 60
```

| Setting | Default | Meaning |
|---|---|---|
| `url` | — | the address of the site; `{device_id}` in it becomes the device's name |
| `allowlist` | empty | what the site may open and load. Empty: everything on the site's own server and nothing else. If you fill it in, list the site's own server too: `https://example.com/* https://cdn.example.com/*` |
| `camera`, `microphone`, `geolocation`, `notifications`, `clipboard_read` | `false` | what the site may use |
| `zoom` | `1.0` | page size |
| `idle_reset_seconds` | `180` | go back to the start page after this long without a touch, on Android also when the screen is turned off; `0`: never |
| `clear_data_on_reset` | `true` | also delete cookies, forms and logins at that moment |
| `screensaver_seconds` | `0` | play the screen saver after this long without a touch (10 to 86400); `0`: never. The file that comes with the kiosk says `300` |
| `pin_hash` | — | the PIN of the staff exit, made with `kioskctl hash-pin 4291`; without it the kiosk has no exit |
| `exit_taps`, `exit_corner` | `7`, `top-left` | how many taps open the PIN pad, and where: `top-left`, `top-right`, `bottom-left`, `bottom-right` or `center` |
| `monitor`, `cursor_autohide_seconds`, `keep_awake` | `0`, `5`, `true` | which screen, hide the mouse pointer, keep the screen on |
| `nightly_reload` | off | reload the site every day, for example at `03:00` |
| `max_webview_mem_mb` | `1500` | restart when the page uses more memory than this; `0`: never |
| `connectivity_check_url` | Google's | the address used to check the connection |
| `device_id`, `site` | the computer's own ID, `kiosk` | the names of the device and of its place in the logs |
| `log_level`, `log_url_detail` | `info`, `path` | how much to log; `log_url_detail`: `host`, `path` or `full` |
| `log_max_mb` | `50` | how much space the logs may use on the device; the oldest are deleted first |
| `project_id` | the key's | the Google Cloud project for the logs |

**Files in the same folder**, all optional. To use your own, keep the name:

| File | What it does |
|---|---|
| `kiosk-offline.mp4` | the video that plays while the site cannot be reached |
| `kiosk-screensaver.mp4` | the screen saver; without it there is none |
| `kiosk-credential.json` | a Google key: the logs also go to Google Cloud. Without it they stay on the device |

<a id="videos"></a>**Videos:** H.264 video in an MP4 file works everywhere. The first touch only ends the
screen saver and opens the start page. With `clear_data_on_reset`, the last visitor's data is deleted
before it starts.

**Typing on a touch screen:** the kiosk has its own on-screen keyboard (English layout). On
Windows it opens when a field is touched, never by a mouse click, so turn off
[Windows' own keyboard](packaging/windows/README.md#touch-keyboard). On Linux it opens for every
field. It does not open for fields inside a frame from another page or in a closed web component.
Android uses the tablet's own keyboard. It is asked not to remember what visitors type.

The file is not signed: whoever can change it decides what the kiosk shows. Make sure the kiosk
account can read but not change it. The few settings that are not listed here, such as
timings of the connection check, are in [`schema.rs`](crates/kiosk-core/src/config/schema.rs).

<a id="old-settings"></a>**From a version before 0.2:** there were two files, and `kiosk-config.json` had
the rules of the site. Move its settings into a new `kiosk.ini` and delete it; until then the kiosk
shows a page that says so. The names are the same without the part before the dot (`content.zoom` is
now `zoom`), except `log_level`, `log_url_detail`, `log_max_mb`, `exit_taps` and `exit_corner`.

## Runtime controls (spec §3.5, §7)

All of these are **native** (Windows, P1) — no page-world JavaScript drives them, so
remote content cannot neutralize them (spec §8).

| Control | Behaviour | Configured by |
|---|---|---|
| **Idle-session reset** | After no user input for `idle_reset_seconds`, the kiosk reloads the home URL. If `clear_data_on_reset`, the **full profile is cleared first** — cookies, storage, IndexedDB, autofill/Web-Data, Login-Data — and re-display is gated until the async clear completes (no next session sees the last one's data). `0` = off. | `idle_reset_seconds`, `clear_data_on_reset` |
| **Exit gesture** | A technician exit. **Two triggers, both open the PIN pad:** (1) `exit_taps` rapid taps in the `exit_corner`; (2) a reserved keyboard chord as a fallback (kept because native tap-capture over a focused WebView2 is not universally guaranteed — spec §3.5). | `exit_taps`, `exit_corner` |
| **PIN pad** | A bundled app-origin page. The PIN is verified with **argon2id** against the per-device `pin_hash` (a PHC string). Correct PIN → the process exits with **code 86** (the launcher treats 86 as an intentional technician exit, not a crash). Wrong PINs trigger an on-device lockout with exponential backoff that **survives a restart** (SEC-05); the backoff is held in memory so a disk-write failure can't erode it. | `pin_hash` |

**No `pin_hash` ⇒ the exit gesture is disabled** (cfg-12) — there is no no-PIN escape. On such
a device the only exit is the OS-level lockdown layer below. Make a `pin_hash` with
`cargo run -p kiosk-core --example kioskctl -- hash-pin 4291`.

## Security & deployment: OS-level lockdown is **mandatory**

**The application cannot enforce OS security boundaries. A device that is not locked down
at the OS level is _not_ a secure kiosk** (spec §1, §7.2, §12/OD-5). In-app shortcut
blocking is defense-in-depth only — it is **documented-unreliable** on a focused WebView2
(see the P0 gate verdict below). The covering boundary is provisioned at deploy time and
is a hard requirement, not an option.

### Windows — Assigned Access **or** Shell Launcher (required)

Use one of Microsoft's kiosk lockdown mechanisms as the covering boundary:

- **Assigned Access** (single-app kiosk), **or**
- **Shell Launcher** — replaces `explorer.exe` with `kiosk-launcher.exe` as the shell.

> ⚠️ **SKU requirement (PF-01 / SEC-07 / §12/OD-5):** Shell Launcher / robust Assigned
> Access require **Windows Enterprise, IoT Enterprise, or Education**. **Windows Pro and
> Home cannot use Shell Launcher** — procurement/imaging must target a supported SKU. This
> is the single most important deployment constraint.

Alongside Assigned Access / Shell Launcher, the imaging baseline (spec §7.2) must also:

- **Disable escape surfaces** via GPO/registry: Task Manager, Run, and registry-editing tools.
- **Disable accessibility hotkeys** that break out of the app: Sticky Keys (5×Shift),
  Filter Keys, Toggle Keys.
- **Neutralize reserved shortcuts:** set `DisableLockWorkstation`, enable "Turn off Windows
  Key hotkeys", and disable the Xbox Game Bar (Win+G). If the public can reach a keyboard,
  also turn on Keyboard Filter (Enterprise, Education and IoT Enterprise only).
- **Turn off touch gestures:** swipes from the screen edges and with three or four fingers.
- **Autologon** into a locked, **unprivileged** kiosk-only local account; disable/secure the
  screensaver by policy.
- **Windows Update:** configure **active hours + reboot deferral + reboot-into-kiosk**
  (autologon + Startup) — otherwise a forced WU reboot lands on the lock screen and the
  in-app watchdog never starts (spec M8).

> **Ctrl+Alt+Del** and a handful of other OS-reserved chords (Win+L, VT switch, etc.) are
> outside *any* user-mode app's control; the baseline above is what closes them. See spec
> §7.2 and the deployment checklist in [`packaging/windows/lockdown.md`](packaging/windows/lockdown.md) §10.

### Linux / Android (summary — see spec §7.2)

- **Linux:** a package for PCs with **Ubuntu 24.04 or 26.04 LTS**. It shows the kiosk in **cage**, a
  window manager for one program, with no desktop behind it. Set the PC up with
  [`packaging/linux/lockdown.md`](packaging/linux/lockdown.md): no log-in screen, no text
  log-ins, no sleep.
- **Android:** tablets with **Android 10 or newer**. Set them up with a USB cable or a QR code
  ([`android/README.md`](android/README.md)). Only an empty tablet can be locked completely. On a
  tablet that already has an account the screen is just pinned, which people can undo.

### Why this is mandatory — the P0 input-capture gate

The P0 feasibility gate measured what in-app code can and cannot swallow over a focused
WebView2 window. Full results and evidence:
[`docs/superpowers/plans/2026-07-06-p0-input-gate-report.md`](docs/superpowers/plans/2026-07-06-p0-input-gate-report.md).

**Verdict: KEYBOARD = PARTIAL, POINTER = PASS.**

- ✅ **WebView2 `AcceleratorKeyPressed`** reliably swallows accelerators the webview
  receives (Ctrl+W, F5, F11) — genuine in-app defense-in-depth.
- ❌ **Low-level keyboard hook cannot contain OS shortcuts.** It is blind to keys the
  focused WebView2 consumes (Tauri #13919), the **Start menu still opens** on the Win key
  (the hook swallows key-down; Start fires on key-up), the **Alt+Tab switcher still flashes**,
  and **Alt+F4 is invisible to it** (the window closes). Touch **edge-swipes** (right→Action
  Center, bottom→Start) bypass the mouse hook entirely.
- ➡️ The app no longer has this hook. **Alt+F4 / Alt+Tab / Win / edge-gesture containment must come from Assigned
  Access / Shell Launcher** and the settings in
  [`packaging/windows/lockdown.md`](packaging/windows/lockdown.md) §3, not from the app
  (spec §12/OD-5). The app also asks Windows to ignore edge swipes while it is full screen,
  but that is not tested on a touch device yet.
- ✅ **Pointer capture works:** the native corner-tap exit gesture (spec §3.5) is seen over
  the focused webview. A keyboard-chord trigger ships alongside it as belt-and-suspenders
  (spec §3.5), so a locked device is never unexitable even where tap-capture is unreliable.

## Known limitations

These are accepted, not open work. Closing them would mean fighting the operating system or
the browser engine, so cover them with the setup named here.

**Windows**

- **System shortcuts:** the app cannot block Alt+Tab, Alt+F4, the Windows key or Ctrl+Alt+Del.
  The keyboard hook that tried to was removed because it did not work (see the gate above).
- **Home and Pro:** they have no Shell Launcher or Keyboard Filter, so they cannot meet the
  secure baseline above. Use them only where the public cannot reach a keyboard or a USB port.
- **Touch gestures:** the app can only ask Windows to ignore edge swipes, and not swipes with
  three or four fingers. Turn both off in Windows. On Home there is no switch for the bottom
  edge, so there only the app's request covers it.
- **Printing:** WebView2 has no switch to turn it off. The app blocks `window.print()` and
  Ctrl+P.

**Linux**

- **First page load:** WebKitGTK installs the network filter in the background, so a request
  to a server that is not allowed can get out during the first load after a start.
- **Blocked requests are not logged:** WebKitGTK does not report what the filter blocked. If the
  filter is missing, nothing is blocked and the log says `egress.filter_absent`: set an alert on it.
- **Frozen display:** if cage itself freezes, nothing restarts it. Power-cycle the device.
- **Root:** the kiosk runs as root unless you give it an account of its own, which is safer
  ([how](packaging/linux/lockdown.md#3-an-account-of-its-own)).

**Android**

- **Weak lock:** without the full lock people can leave the kiosk, and after a restart Android may
  ask to confirm the pinned screen.
- **Allowed addresses:** Android does not show the app where a request inside a page is redirected
  to, nor WebSocket connections. Those can reach servers that are not in the allowlist. The page
  itself cannot leave it.
- **Memory:** there is no limit for the page (`max_webview_mem_mb` does nothing). If
  Android ends the page to free memory, the site opens again.
- **Barcode scanners and USB keyboards:** while one is connected, Android may hide its on-screen
  keyboard (many scanners count as a keyboard). Android has a setting to show it anyway, under
  "Physical keyboard".
- **Old web view:** if Android System WebView cannot delete everything at once, a site cannot use
  service workers or cache storage while `clear_data_on_reset` is on. The web view that
  Android 10 came with cannot block cache storage either, so files a site keeps there stay. Update it.
- **Settings without effect:** `monitor`, `cursor_autohide_seconds`,
  `scheme_allowlist`, `allow_text_selection`, and the permissions `notifications` and
  `clipboard_read`. Links never open another app.
- **Google key:** it is only in the app's private storage, which other apps cannot read. It does not
  fit in the QR code.

**All platforms**

- **Google key:** on Windows and Linux it is a plain file that only the kiosk account and the
  system may read, not an entry in protected system storage. Accepted on 2026-12-29 on two
  conditions: the disk is encrypted, and each device has its own key that may only write logs.
- **Suspended app:** the hang check runs inside the app, so it does not notice when the whole
  process is suspended.
- **PDFs:** they are not blocked. Do not link to them from the kiosk site.
