# Windows

There is no installer. `kiosk-windows-x64.zip` holds one folder, `kiosk`. Unpack it into
`C:\Program Files`, so that the kiosk account can read `C:\Program Files\kiosk` but not change
it, and set the address of your site in `kiosk.ini`. Changing files there needs an administrator:
open Notepad with **Run as administrator**. Then start `kiosk-launcher.exe`.

The programs are not signed, so Windows may say **"Windows protected your PC"** the first time.
Choose **More info**, then **Run anyway**, or run the setup script below, which marks the files as
safe.

| File | What it is |
|---|---|
| `kiosk-launcher.exe` | starts the kiosk and starts it again after a crash; this is the one to run |
| `kiosk-main.exe` | the kiosk itself |
| `kiosk.ini` | the settings: the address, the staff PIN, idle reset, and so on |
| `kiosk-offline.mp4` | the video that plays while the site cannot be reached |
| `kiosk-screensaver.mp4` | the screen saver; delete it if you do not want one |
| `kiosk-credential.json` | optional, not in the zip: a Google key, to send the logs to Google Cloud |
| `setup.ps1`, `KioskLauncher.xml` | optional: start at sign-in, see below |

The [project page](https://github.com/ptrkhh/kiosk-browser#settings) explains the settings.
Restart the kiosk after a change.

Only 64-bit Intel and AMD PCs are supported. The kiosk needs Microsoft's WebView2 Runtime, which
is part of Windows 11; on Windows 10 install the
[Evergreen Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) first.

Lock the PC down with [`lockdown.md`](lockdown.md): the app alone does not make a safe kiosk.

## Start at sign-in

`setup.ps1` is optional. It makes the kiosk start when the kiosk account signs in, and lets only
that account and administrators open the logs. If there is a Google key in the folder, only the
kiosk account and Windows itself can read it afterwards. Run it as administrator with the name of
your account, and again after you add or replace a key. It also takes back any right of other accounts
to change the folder, which it can still have if you moved it there from somewhere else:

```powershell
powershell -ExecutionPolicy Bypass -File "C:\Program Files\kiosk\setup.ps1" -Account kiosk
```

Always add `-NoAutoStart` if you use Shell Launcher, which starts the kiosk itself. `-Remove` instead
stops the start at sign-in.

## Touch keyboard

The kiosk has its own on-screen keyboard. Turn off the one of Windows, or both can appear: sign in
as the kiosk account and set **Settings > Time & language > Typing > Touch keyboard > Show the
touch keyboard** to **Never**. On Windows 10 turn off **Settings > Devices > Typing > Show the touch
keyboard when not in tablet mode and there's no keyboard attached**.

## Update

**From 0.2.0:** first change `pin_hash` in `kiosk.ini` to the PIN itself, such as `pin = 4291`.
Otherwise the kiosk shows an error page that has no staff exit. Delete `kioskctl.exe`.

End the kiosk with the staff exit, copy `kiosk-main.exe` and `kiosk-launcher.exe` from the new zip
over the old ones, and restart the PC. Do not unpack the whole zip over the folder: that would
replace your settings.

From a version before 0.2: also copy the two videos, `kiosk-offline.mp4` and
`kiosk-screensaver.mp4`, and take the new `kiosk.ini` as well. There is only
[one settings file](https://github.com/ptrkhh/kiosk-browser#old-settings) now.

## Logs

Without a Google key the logs stay on the PC, in `C:\ProgramData\kiosk\spool`: `main` has
those of the app, `launcher` those of the watchdog.
