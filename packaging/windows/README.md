# Windows

There is no installer. The kiosk is one folder; put it in `C:\Program Files\kiosk`, where the
kiosk account can read it but not change it:

| File | What it is |
|---|---|
| `kiosk-launcher.exe` | starts the kiosk and starts it again after a crash; this is the one to run |
| `kiosk-main.exe` | the kiosk itself |
| `kiosk.ini` | settings of this device: the address, its name, the staff PIN |
| `kiosk-config.json` | settings of the site: allowed addresses, idle reset, and so on |
| `kiosk-offline.mp4` | the video that plays while the site cannot be reached |
| `kiosk-credential.json` | optional: a Google key, to send the logs to Google Cloud |

Start from the files in [`dist-template`](../../dist-template). The
[README](../../README.md#settings) explains the settings.

Build the two programs with `cargo build --release -p kiosk-main -p kiosk-launcher`. Only
64-bit Intel and AMD PCs are supported. The kiosk needs Microsoft's WebView2 Runtime, which
is part of Windows 11; on Windows 10 install the
[Evergreen Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) first.

Lock the PC down with [`lockdown.md`](lockdown.md): the app alone does not make a safe kiosk.

## Start at sign-in

[`KioskLauncher.xml`](KioskLauncher.xml) is a Scheduled Task that starts the launcher when the
kiosk account signs in. Run this as administrator, with the name of your account:

```powershell
$account = 'kiosk'
$folder = 'C:\Program Files\kiosk'
$sid = (Get-LocalUser -Name $account -ErrorAction Stop).SID.Value
$xml = (Get-Content -Raw "$folder\KioskLauncher.xml").
  Replace('__KIOSK_ACCOUNT_SID__', $sid).
  Replace('__LAUNCHER_PATH__', "$folder\kiosk-launcher.exe")
Register-ScheduledTask -TaskName KioskLauncher -Xml $xml -Force
```

The task must not restart the launcher itself: the launcher does that, and a restart by
Windows would undo the staff exit. Do not use the task together with Shell Launcher.

## Logs

Without a Google key the logs stay on the PC, in `C:\ProgramData\kiosk\spool`: `main` has
those of the app, `launcher` those of the watchdog.
