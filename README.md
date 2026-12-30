<p align="center">
  <img src="crates/kiosk-main/icons/icon.png" alt="" width="96" />
</p>

<h1 align="center">Kiosk</h1>

<h3 align="center">One website, full screen, and nothing else.</h3>

<p align="center">
  Turns a Windows PC, an Ubuntu PC or an Android tablet into a public screen that runs by itself.
</p>

<p align="center">
  <a href="https://github.com/ptrkhh/kiosk-browser/releases"><b>Download</b></a>
  &nbsp;·&nbsp; <a href="#get-started">Get started</a>
  &nbsp;·&nbsp; <a href="#day-to-day">Day to day</a>
  &nbsp;·&nbsp; <a href="#settings">Settings</a>
  &nbsp;·&nbsp; <a href="#something-is-wrong">Help</a>
  &nbsp;·&nbsp; <a href="#known-limitations">Limits</a>
</p>

> **A test version.** It is tested automatically on all three systems, but has not run on real kiosks
> yet. Go through the [checklist for real devices](docs/testing/real-device-checklist.md) first.

## What it does

- **Only your site.** No menus, new windows, downloads or other addresses.
- **Fresh for every visitor.** After a while without a touch it goes back to the start page and deletes
  cookies, forms and logins. A screen saver can play until somebody touches the screen.
- **Keeps going.** It plays a video while the site cannot be reached, and starts again after a crash or a hang.
- **A way out for staff.** Taps in a corner, then a PIN.
- **Made for touch,** with its own on-screen keyboard on Windows and Ubuntu.
- **One settings file.** No server and no account. Logs stay on the device, or go to Google Cloud if you
  add a key.

## Get started

Use a device that is only a kiosk. **The app alone does not make it safe:** the set-up also turns off what
belongs to the system, such as swipes from the edge of the screen.

| | You need | Set it up | Guide |
|---|---|---|---|
| **Windows** | Windows 10 or 11, Intel or AMD | Unpack the zip into `C:\Program Files`, run `setup.ps1` as administrator, restart | [Windows](packaging/windows/README.md) |
| **Ubuntu** | Ubuntu 24.04 or 26.04, Intel or AMD | Install the `.deb`, run `kiosk-setup`, restart | [Ubuntu](packaging/linux/lockdown.md) |
| **Android** | Android 10 or newer | An empty tablet and a USB cable for the full lock. Only trying it out? Open the APK | [Android](android/README.md) |

The set-up on Windows and Ubuntu asks for the address of your site and a PIN. Follow the guide: it says
what to do **before** you start, so that you can get back in.

Can the public reach a keyboard or a USB port? Then read [Lock Windows down](packaging/windows/lockdown.md) too.

## Day to day

**To leave the kiosk,** tap seven times quickly in the top left corner and type the PIN. With a keyboard,
Ctrl+Alt+Shift+K opens the PIN pad too (not on Android). The kiosk stays closed until the next start. Wrong
PINs lock the pad for longer and longer. Without a `pin` there is no such exit. Use another PIN on each device.

| You want to | Windows | Ubuntu | Android |
|---|---|---|---|
| **Get to the desktop or a command line** | [Getting out](packaging/windows/README.md#getting-out) | SSH from another computer | [Staff exit](android/README.md#staff-exit) |
| **Change a setting** | Edit `C:\Program Files\kiosk\kiosk.ini` [as administrator](packaging/windows/README.md#files), restart the PC | Edit `/etc/kiosk/kiosk.ini`, then `systemctl restart kiosk` | Change your folder, [run the USB script again](android/README.md#change-settings-videos-or-the-google-key) |
| **Use your own videos** | Replace them next to `kiosk.ini` | Put them next to `kiosk.ini` | The same script |
| **Update** | [Copy four files, run `setup.ps1`](packaging/windows/README.md#update) | [Install the new `.deb`](packaging/linux/lockdown.md#update). The browser part needs this too | [Run the script with the new APK](android/README.md#update-the-app) |
| **Read the logs** | [`C:\ProgramData\kiosk\spool`](packaging/windows/README.md#logs) | [`/var/lib/kiosk/spool`](packaging/linux/lockdown.md#settings) | [With `adb`](android/README.md#logs) |
| **Get in without the PIN** | [Hold Shift while it starts](packaging/windows/README.md#getting-out) | SSH | Full lock: only a factory reset. Weak lock: undo the pinning |
| **Make it a normal device again** | [`setup.ps1 -Remove`](packaging/windows/README.md#other-ways-to-run-it) | [`kiosk-setup --remove`](packaging/linux/lockdown.md#remove) | [Release it](android/README.md#give-a-tablet-back) |

## Settings

Everything is in **`kiosk.ini`**, the same file on every system:

| | Where it is |
|---|---|
| **Windows** | `C:\Program Files\kiosk\kiosk.ini` |
| **Ubuntu** | `/etc/kiosk/kiosk.ini` |
| **Android** | Inside the app. You type it there at the first start, or the USB script copies it from [`my-settings`](android/README.md#prepare-your-settings) |

The file that comes with the kiosk lists every setting with an explanation; remove the `;` in front of a
line to switch it on. Only `url` is required:

```ini
url = https://example.com/
pin = 4291
```

It is read when the kiosk starts, so restart it after a change. With a wrong value the kiosk shows the
error instead of the site. A misspelled name only gives a warning in the log.

**Whoever can change this file decides what the kiosk shows, and whoever can read it knows the PIN.** The
kiosk account must not be able to change it.

<details>
<summary><b>All settings</b></summary>

| Setting | Default | Meaning |
|---|---|---|
| `url` | — | the address of the site; `{device_id}` in it becomes the device's name |
| `allowlist` | empty | what the site may open and load. Empty: everything on the site's own server and nothing else (with and without `www.` is the same server). If you fill it in, list the site's own server too. `/*` or `/` at the end means everything below that address: `https://example.com/* https://cdn.example.com/*` |
| `camera`, `microphone`, `geolocation`, `notifications`, `clipboard_read` | `false` | what the site may use. `clipboard_read` works only on Windows |
| `zoom` | `1.0` | page size, 0.5 to 3 |
| `allow_text_selection` | `false` | visitors can select text (not on Android) |
| `scheme_allowlist` | empty | links that may open another app, such as `mailto tel` (not on Android). The other app can be a way out of the kiosk |
| `idle_reset_seconds` | `180` | go back to the start page after this long without a touch, on Android also when the screen is turned off; at least 10; `0`: never |
| `clear_data_on_reset` | `true` | delete cookies, forms and logins at that moment, and also when the kiosk starts, the screen saver plays and `nightly_reload` runs. Is the site itself behind a login that must stay? Then `false` |
| `screensaver_seconds` | `0` | play the screen saver after this long without a touch (10 to 86400); `0`: never. The file that comes with the kiosk says `300` |
| `pin` | — | the PIN of the staff exit, only digits; without it the kiosk has no exit |
| `exit_taps`, `exit_corner` | `7`, `top-left` | how many taps (3 to 10) open the PIN pad, and where: `top-left`, `top-right`, `bottom-left`, `bottom-right` or `center` |
| `monitor`, `cursor_autohide_seconds`, `keep_awake` | `0`, `5`, `true` | which screen (Windows only; `0` is the first), hide the mouse pointer after this many seconds, keep the screen on |
| `nightly_reload` | off | reload the site every day at this local time, for example `03:00` |
| `max_webview_mem_mb` | `1500` | restart when the page uses more memory than this (256 to 8192); `0`: never |
| `connectivity_check_url` | Google's | the address used to check the connection |
| `device_id`, `site` | the computer's own ID, `kiosk` | the names of the device and of its place in the logs |
| `log_level` | `info` | how much to log: `debug`, `info`, `warning`, `error` or `critical` |
| `log_max_mb` | `50` | how much space the logs may use on the device (5 to 1024); the oldest are deleted first |
| `project_id` | the key's | the Google Cloud project for the logs |

A line is `name = value`. What comes after a space and a `;` is a comment. The order does not matter.

</details>

<details id="videos">
<summary><b>Videos and the Google key</b>: files in the same folder</summary>

All are optional. To use your own, keep the name:

| File | What it does |
|---|---|
| `kiosk-offline.mp4` | the video that plays while the site cannot be reached |
| `kiosk-screensaver.mp4` | the screen saver; without it there is none |
| `kiosk-credential.json` | a Google key: the logs also go to Google Cloud. Without it they stay on the device |

H.264 video in an MP4 file works everywhere. The first touch only ends the screen saver and opens the
start page. With `clear_data_on_reset`, the last visitor's data is deleted before it starts.

</details>

<details id="old-settings">
<summary><b>Coming from version 0.2.0 or older</b>: change the file before you update</summary>

**From a version before 0.2:** there were two files, and `kiosk-config.json` had the rules of the site. Move its
settings into a new `kiosk.ini` and delete it; until then the kiosk shows a page that says so. The names are
the same without the part before the dot (`content.zoom` is now `zoom`), except `log_level`, `log_max_mb`,
`exit_taps` and `exit_corner`. A Google key must be called `kiosk-credential.json`.

**From 0.2.0:** write `pin = 4291` instead of `pin_hash`, and `nightly_reload` instead of
`restart_app`, and delete `timezone`. Do that **before** you update: until then the kiosk shows a page
that says so, and that page has no staff exit. The settings for the timing of internal checks are gone.

</details>

## Something is wrong

<details id="missing">
<summary><b>Pictures, the layout or a log-in are missing</b></summary>

Most sites load parts of their pages from other servers, and the kiosk blocks those until they are in
`allowlist`. To find them:

1. Open the site in Chrome or Edge on another computer, press F12 and choose **Network**.
2. Right-click the title row of the list, switch on **Domain** and load the page again.
3. Add the servers that belong to the site, each as `https://server/*`, with a space between them.
   `https://*.example.com/*` stands for every server whose name ends in `.example.com`. Leave out
   advertising and statistics.

Visitors can then also open pages on these servers, if the site has links to them. On Windows and Android
the log names what was blocked (`nav.blocked`). For Wikipedia the line is:

```ini
allowlist = https://en.wikipedia.org/* https://*.wikimedia.org/*
```

</details>

<details>
<summary><b>The site does not open at all</b></summary>

Some sites send visitors to another address, a phone or a tablet for example to `m.example.com`. Use that
address as `url`, or add it to `allowlist`.

</details>

<details>
<summary><b>The on-screen keyboard</b> does not open, or there are two</summary>

The kiosk has its own keyboard (English layout). On Windows it opens when a field is touched, never by a
mouse click, so turn off [Windows' own keyboard](packaging/windows/README.md#touch-keyboard). On Ubuntu it
opens for every field. It does not open for fields in a closed web component, inside a frame from another
page or, on Ubuntu, inside any frame. Android uses the tablet's own keyboard. It is asked not to remember
what visitors type.

</details>

Something else? [Open an issue](https://github.com/ptrkhh/kiosk-browser/issues), best with the version, the
system and the logs. Remove what is private from the logs first.

## Known limitations

These are accepted, not open work. Closing them would mean fighting the operating system or the browser
engine.

<details>
<summary><b>Windows</b>: system shortcuts, Home and Pro, touch gestures, printing, WebSocket</summary>

- **System shortcuts:** the app cannot block Alt+Tab, Alt+F4, the Windows key or Ctrl+Alt+Del.
  The keyboard hook that tried to was removed because it did not work.
- **Home and Pro:** they have no Shell Launcher or Keyboard Filter, so they cannot be locked
  completely. Use them only where the public cannot reach a keyboard or a USB port.
- **Touch gestures:** the app can only ask Windows to ignore edge swipes, and not swipes with
  three or four fingers. `setup.ps1` turns both off in Windows; on Home check the switches yourself.
- **Printing:** WebView2 has no switch to turn it off. The app blocks `window.print()` and
  Ctrl+P.
- **WebSocket connections:** WebView2 does not show them to the app. They can reach servers that are
  not in the allowlist.

Why the app cannot block the shortcuts itself was
[measured](docs/superpowers/plans/2026-07-06-p0-input-gate-report.md).

</details>

<details>
<summary><b>Ubuntu</b>: first page load, logs of blocked requests, login boxes, frozen display</summary>

- **First page load:** WebKitGTK installs the network filter in the background, so a request
  to a server that is not allowed can get out during the first load after a start.
- **Blocked requests are not logged:** WebKitGTK does not report what the filter blocked. If the
  filter is missing, nothing is blocked and the log says `egress.filter_absent`: set an alert on it.
- **Pages behind the browser's own login box:** the box does not open, so the server's "not allowed"
  page shows. A login that is part of the page works. Android is the same.
- **Frozen display:** if cage itself freezes, nothing restarts it. Power-cycle the device.

</details>

<details>
<summary><b>Android</b>: weak lock, redirects, QR code, memory, settings without effect</summary>

- **Weak lock:** without the full lock people can leave the kiosk, and after a restart Android may
  ask to confirm the pinned screen.
- **Allowed addresses:** Android does not show the app where a request inside a page is redirected
  to, nor WebSocket connections. Those can reach servers that are not in the allowlist. The page
  itself cannot leave it.
- **QR code:** Google only lets apps it has approved be installed during a set-up with a QR code, so a
  tablet may refuse the kiosk there. Set it up with USB.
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

</details>

<details>
<summary><b>All systems</b>: Google key, uploads, PDFs</summary>

- **Google key:** on Windows and Linux it is a plain file that only the kiosk account and the
  system may read, not an entry in protected system storage. Accepted on 2026-12-29 on two
  conditions: the disk is encrypted, and each device has its own key that may only write logs.
- **Suspended app:** the hang check runs inside the app, so it does not notice when the whole
  process is suspended.
- **Uploads:** a button to choose a file does nothing, because the window for it shows the files of
  the device.
- **PDFs:** they are not blocked. Do not link to them from the kiosk site.

</details>

## Build it yourself

```bash
cargo build --workspace
cargo run -p kiosk-main -- --windowed --config <dir>   # <dir>: a copy of dist-template/
cargo test --workspace
```

`--safe` instead shows the built-in error page. Before every commit: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`. For Android see
[its guide](android/README.md#build-it-yourself).

<details>
<summary><b>How it is made</b></summary>

Rust and [Tauri 2](https://tauri.app) on the PCs, Rust and a small Kotlin app on Android.

| Crate | Role |
|---|---|
| `kiosk-core` | platform-agnostic library (config, telemetry, …); host-testable; never depends on Tauri or any per-OS API |
| `kiosk-runtime` | what every app shares above `kiosk-core`: timers, connection check, sending logs, idle time, PIN lockout |
| `kiosk-main` | the Tauri 2 app — the fullscreen kiosk window; it checks itself and ends when it hangs, so a device must start `kiosk-launcher` |
| `kiosk-launcher` | the watchdog — starts `kiosk-main` and starts it again when it ends (backoff, safe mode, Job-Object kill-on-close, single-instance mutex) |
| `kiosk-android` | the same for Android, as a library for the small Kotlin app in [`android/`](android) |

Every change is tested with more than 500 unit tests, on Windows, in a virtual PC with both Ubuntu versions
and on simulated tablets with Android 10, 14, 15 and 16. The
[design](docs/superpowers/specs/2026-07-05-kiosk-browser-design.md) and the
[plans](docs/superpowers/plans/) are in the repository.

</details>

<details>
<summary><b>On an ARM64 Windows PC</b></summary>

The kiosk itself is only for x64 (`x86_64-pc-windows-msvc`), but you can build it there.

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

The resulting x64 binary runs under emulation and behaves the same.

</details>
