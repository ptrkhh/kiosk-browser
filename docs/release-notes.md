**A test version.** Everything a computer can test by itself is tested on Windows, on Ubuntu 24.04
and 26.04, and on simulated Android tablets. It has not run on real kiosks yet. Please go through the
[checklist for real devices](https://github.com/ptrkhh/kiosk-browser/blob/main/docs/testing/real-device-checklist.md)
before you put it in front of the public.

| Your device | File | Guide |
|---|---|---|
| Windows 10 or 11 PC | `kiosk-windows-x64.zip` | `README.md` in the zip |
| Ubuntu 24.04 or 26.04 PC | `kiosk_0.2.1_amd64.deb` | [Ubuntu](https://github.com/ptrkhh/kiosk-browser/blob/main/packaging/linux/lockdown.md) |
| Android 10 or newer tablet | `kiosk-android.apk` and `kiosk-android-setup.zip` | `README.md` in the zip |

**New since 0.2.1**

- **Windows: one command makes the PC a kiosk**, and the same command with `-Remove` undoes it. It makes the
  account, signs it in by itself, and turns off swipes, shortcuts, sleep and restarts during the day.

**New in 0.2.1**

- **The staff PIN is written as it is**, `pin = 4291`, instead of a hash. Coming from 0.2.0,
  change `pin_hash` in your `kiosk.ini` **before you update**: until then the kiosk shows an error page
  that has no staff exit. `kioskctl` is gone.
- **Android without a computer:** open the APK on the tablet, type the address, touch **Start**.
- Fewer settings: `nightly_reload` replaces `restart_app`, and the ones for the time zone and for
  internal timings are gone.
- **Windows:** `max_webview_mem_mb` now also restarts a page that uses more and more memory slowly.

**New in 0.2.0**

- **One settings file, `kiosk.ini`.** If you still have a `kiosk-config.json`,
  [move its settings](https://github.com/ptrkhh/kiosk-browser#old-settings) first; the kiosk shows
  an error until then. The settings from a server and the Windows installer are gone.
- Google Cloud logging is optional. Without a key the logs stay on the device.
- A video plays while the site cannot be reached, and there is a screen saver.
- The kiosk has its own on-screen keyboard on Windows and Linux.
- One package for both Ubuntu versions, set up with one command, and an app for Android tablets.

**Good to know**

- The Windows programs are not signed, so Windows warns at the first start.
- The app alone does not make a safe kiosk: lock the device down with the guide.
- [Known limitations](https://github.com/ptrkhh/kiosk-browser#known-limitations)
