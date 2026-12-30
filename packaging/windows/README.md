# Windows

For 64-bit PCs (Intel or AMD) with Windows 10 or 11. Use a PC that is only a kiosk.

<a id="set-up"></a>
## Set up

1. Unpack `kiosk-windows-x64.zip` into `C:\Program Files`, so that there is a folder
   `C:\Program Files\kiosk`.
2. Open **PowerShell** with **Run as administrator** and type:

   ```powershell
   powershell -ExecutionPolicy Bypass -File "C:\Program Files\kiosk\setup.ps1"
   ```

3. Restart the PC. Windows signs in by itself and opens the kiosk.
4. Only the first time, Windows 11 opens its Start menu over the kiosk. Touch the page next to it once.

`setup.ps1` says what it is going to do and asks for the address of the site and the PIN of the staff
exit. It makes a Windows account `kiosk` that is not an administrator, with a random password that nobody
needs to know, and turns off what leads out of the kiosk: some shortcuts, swipes from the edge of the
screen, the touch keyboard of Windows, sleep, and restarts for updates during the day. It writes the old
settings down first.

**It cannot block everything.** Keep keyboards and USB ports out of reach of the public, and read
[`lockdown.md`](lockdown.md): it has the list of all changes, what to test on your device, and what
Windows Enterprise can do besides.

<a id="before-you-start"></a>
### Before you start

- **Know the password of your own administrator account.** You need it to get back in.
- **Windows 10:** install Microsoft's
  [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) first. Windows 11 has it.
- **Windows 11: Smart App Control.** The programs of the kiosk are not signed, and Smart App Control can
  block them without a way to allow them. Look in **Windows Security > App & browser control > Smart App
  Control settings** and choose **Off**. `setup.ps1` warns you if it is on. More from
  [Microsoft](https://support.microsoft.com/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003).
- **"Windows protected your PC"** can appear if you start a program before `setup.ps1` has run. Choose
  **More info**, then **Run anyway**.
- A PC that belongs to a company's domain or to Microsoft Entra ID is refused, see
  [`lockdown.md`](lockdown.md#a-pc-that-a-company-manages).

### Other ways to run it

It is safe to run it again. **Do that after an update, after you add or replace a Google key, and after
you rename the PC.** It only asks for what is missing.

| Add this | What it does |
|---|---|
| `-Account NAME` | uses another name than `kiosk`, or an account that is there already. That account gets a new password, unless Windows signs in with it by itself already |
| `-NoAutoStart` | does not start the kiosk at sign-in, for [Shell Launcher](lockdown.md#6-shell-launcher-enterprise-education-iot-enterprise-last), which does that itself. Add it every time then |
| `-Yes` | does not ask before the start |
| `-Remove` | makes the PC a normal one again: puts all settings of Windows back as they were. The account and its files stay |
| `-RemoveAccount` | the same, and deletes the account and its files if `setup.ps1` made it |

<a id="getting-out"></a>
## Getting out

1. Tap seven times in the top left corner of the screen and type the PIN. The desktop of Windows appears.
2. Open **Start**, choose **kiosk** at the bottom and then **Sign out**. Windows stays at the sign-in screen.
3. Choose your administrator account at the bottom left and type its password.

When you are done, restart the PC, and the kiosk comes back.

If the staff exit does not work, or there is no PIN: restart the PC and
[hold down **Shift**](https://learn.microsoft.com/troubleshoot/windows-server/user-profiles-and-logon/turn-on-automatic-logon)
on a keyboard until the sign-in screen appears.

## Files

| File | What it is |
|---|---|
| `kiosk.ini` | the settings: the address, the staff PIN, idle reset, and so on |
| `kiosk-launcher.exe` | starts the kiosk and starts it again after a crash; this is the one to run |
| `kiosk-main.exe` | the kiosk itself |
| `kiosk-offline.mp4` | the video that plays while the site cannot be reached |
| `kiosk-screensaver.mp4` | the screen saver; delete it if you do not want one |
| `kiosk-credential.json` | optional, not in the zip: a Google key, to send the logs to Google Cloud |
| `setup.ps1`, `KioskLauncher.xml` | the set-up |

The [project page](https://github.com/ptrkhh/kiosk-browser#settings) explains the settings. To change
them, open Notepad with **Run as administrator**, and restart the kiosk afterwards.

## Touch keyboard

The kiosk has its own on-screen keyboard, so `setup.ps1` turns off the one of Windows. If both appear,
sign in as the kiosk account and set **Settings > Time & language > Typing > Touch keyboard > Show the
touch keyboard** to **Never**. On Windows 10 turn off **Settings > Devices > Typing > Show the touch
keyboard when not in tablet mode and there's no keyboard attached**.

## Update

**From 0.2.0:** first change `pin_hash` in `kiosk.ini` to the PIN itself, such as `pin = 4291`.
Otherwise the kiosk shows an error page that has no staff exit. Delete `kioskctl.exe`.

End the kiosk with the staff exit. Copy `kiosk-main.exe`, `kiosk-launcher.exe`, `setup.ps1` and
`KioskLauncher.xml` from the new zip over the old ones, run `setup.ps1` again and restart the PC. Do not
unpack the whole zip over the folder: that would replace your settings.

From a version before 0.2: also copy the two videos, `kiosk-offline.mp4` and
`kiosk-screensaver.mp4`, and take the new `kiosk.ini` as well. There is only
[one settings file](https://github.com/ptrkhh/kiosk-browser#old-settings) now.

## Logs

Without a Google key the logs stay on the PC, in `C:\ProgramData\kiosk\spool`: `main` has
those of the app, `launcher` those of the watchdog. Only the kiosk account and administrators can open
them.
