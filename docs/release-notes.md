**A test version.** Everything a computer can test by itself is tested on Windows, on Ubuntu 24.04
and 26.04, and on simulated Android tablets. It has not run on real kiosks yet. Please go through the
[checklist for real devices](https://github.com/ptrkhh/kiosk-browser/blob/main/docs/testing/real-device-checklist.md)
before you put it in front of the public.

| Your device | File | Guide |
|---|---|---|
| Windows 10 or 11 PC | `kiosk-windows-x64.zip` | `README.md` in the zip |
| Ubuntu 24.04 or 26.04 PC | `kiosk_0.2.3_amd64.deb` | [Ubuntu](https://github.com/ptrkhh/kiosk-browser/blob/main/packaging/linux/lockdown.md) |
| Android 10 or newer tablet | `kiosk-android.apk` and `kiosk-android-setup.zip` | `README.md` in the zip |

**New in 0.2.3**

- **Windows: the staff exit works by touch.** Until now the taps in the corner only counted with a mouse or
  a touchpad. If your kiosk has only a touch screen, update it.
- **`kiosk.ini` lists every setting,** with an explanation. An update does not change your own file. The new
  one is in the zip files, and on Ubuntu it is `/usr/share/kiosk/kiosk.ini.example`.
- A shorter [project page](https://github.com/ptrkhh/kiosk-browser), with a table for the day-to-day work.

**New in 0.2.2**

- **Closed ways out:** a button to choose a file no longer opens a window with the files of the PC
  (Windows and Linux). Everybody should update.
- **Windows: one command makes the PC a kiosk**, and one undoes it: an account for the kiosk, automatic
  sign-in, no swipes from the edge, no sleep. A PC that is a kiosk already: run the new `setup.ps1` too,
  with `-Account NAME` if its account is not called `kiosk`. That account gets a new, secret
  password, unless Windows signs in with it by itself already.
- **Nothing is left of the last visitor:** the clipboard, the browser history, log-ins in the browser's
  own box and forms that ask "leave the page?" are cleared too, and every start of the kiosk begins by
  deleting. A site that needs a login that stays: `clear_data_on_reset = false`.
- **Your site may redirect** from `http://` to `https://` and to or from `www.`; until now the kiosk
  blocked that.
- **It keeps going when nobody is there:** a site that never finishes loading (a camera picture, say) no
  longer restarts the kiosk every 90 seconds. A server that does not answer, or on Ubuntu one that
  answers with an error, brings the offline video instead of a black screen or an error page. Windows
  now restarts the kiosk when the page hangs. A video that failed is tried again.
- **Windows:** a dead link on your site shows the site's own "not found" page. Until now it brought the
  offline video.
- **The on-screen keyboard** works with more sites, such as search boxes that show suggestions.
- **Ubuntu:** the site has sound, and the calendar of a date field closes when you touch elsewhere.
  `kiosk-setup` waits while Ubuntu installs its own updates.
- **Android:** use USB to lock a tablet. Google may refuse the way with a QR code, because it only
  allows apps it has approved.
- **`kiosk.ini`:** a value can have a `#` in it, such as `Lobby #2`; for a comment put a space on both
  sides of the `#`, or use `;`. `idle_reset_seconds` is at least 10. An `allowlist` address that ends in
  `/` now allows everything below it. `log_url_detail` did nothing and is gone.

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
