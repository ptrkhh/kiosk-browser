# Lock a Windows PC down

The app alone does not make a safe kiosk: it cannot block what belongs to Windows, such as Alt+Tab
or Ctrl+Alt+Del. [`setup.ps1`](README.md#set-up) does what every edition of Windows allows. This page
says what that is, how to check it, and what you can add. Use a PC that is only a kiosk.

## What your edition can do

| | Home | Pro | Enterprise, Education, IoT Enterprise |
|---|---|---|---|
| `setup.ps1` | yes, but see below | yes | yes |
| Encrypt the disk with BitLocker | no | yes | yes |
| Block keys (Keyboard Filter) | no | no | yes |
| Show no desktop at all (Shell Launcher) | no | no | yes |

**On Home and Pro keep keyboards, and USB ports that take one, out of reach.** With a keyboard
people can get out of the kiosk there.

**On Home** Microsoft does not promise that the settings for swipes and update hours work. Set them by
hand too:

- After the staff exit, still signed in as `kiosk`: **Settings > Bluetooth & devices > Touch**, turn off
  **Three- and four-finger touch gestures** and both switches under **Touch screen edge gestures**.
- As administrator: **Settings > Windows Update > Advanced options > Active hours**, the hours in which
  the PC must not restart.

## What setup.ps1 changes

It writes the old values down first, in `C:\ProgramData\kiosk-setup`, which only administrators can
open. `-Remove` puts them back.

| For the whole PC | Value | Source |
|---|---|---|
| Signs in by itself after a start | `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon`: `AutoAdminLogon` 1, `DefaultUserName`, `DefaultDomainName`; no `DefaultPassword`, `AutoLogonCount` or `ForceAutoLogon`. The password is an LSA secret, as with Microsoft's own Autologon | [1][autologon] |
| Does not lock itself after an update | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System`: `DisableAutomaticRestartSignOn` 1 | [2][arso] |
| No "Switch user" | same key: `HideFastUserSwitching` 1 | [3][logon] |
| No animation at the first sign-in | same key: `EnableFirstLogonAnimation` 0 | [3][logon] |
| No questions about privacy | `HKLM\SOFTWARE\Policies\Microsoft\Windows\OOBE`: `DisablePrivacyExperience` 1 | [4][privacy] |
| No swipes from the edge of the screen | `...\Windows\EdgeUI`: `AllowEdgeSwipe` 0 | [5][edge] |
| No Game Bar and no recording | `...\Windows\GameDVR`: `AllowGameDVR` 0 | [6][game] |
| Restarts for updates from 22:00 to 7:00 | `...\Windows\WindowsUpdate`: `SetActiveHours` 1, `ActiveHoursStart` 7, `ActiveHoursEnd` 22. Hours that are there already stay | [7][restart] |
| Screen, sleep and hibernation: never while plugged in | `powercfg`: `VIDEOIDLE`, `STANDBYIDLE`, `HIBERNATEIDLE` 0 | [8][powercfg] |

| Only for the kiosk account | Value in its own registry | Source |
|---|---|---|
| No Task Manager, registry editor, lock or new password | `Software\Microsoft\Windows\CurrentVersion\Policies\System`: `DisableTaskMgr`, `DisableRegistryTools`, `DisableLockWorkstation`, `DisableChangePassword` 1 | [9][cad], [10][regedit] |
| No Run window, no Windows key shortcuts, no "Sign out" after Ctrl+Alt+Del | `...\Policies\Explorer`: `NoRun`, `NoWinKeys`, `NoLogoff` 1 | [11][start], [12][explorer], [9][cad] |
| No Sticky Keys, Filter Keys, Toggle Keys and their shortcuts | `Control Panel\Accessibility`: `Flags` 506, 122, 58 | [13][sticky], [14][filter], [15][toggle] |
| No screen saver of Windows | `Software\Policies\Microsoft\Windows\Control Panel\Desktop`: `ScreenSaveActive` 0 | [16][saver] |
| No swipes with three or four fingers | `Control Panel\Desktop`: `TouchGestureSetting` 0 | [17][fingers] (\*) |
| No touch keyboard of Windows | `Software\Microsoft\TabletTip\1.7`: `TouchKeyboardTapInvoke`, `EnableDesktopModeAutoInvoke` 0 | [18][touch] (\*) |
| No "Let's finish setting up", welcome page or tips | `Software\Microsoft\Windows\CurrentVersion`: `UserProfileEngagement\ScoobeSystemSettingEnabled`, `ContentDeliveryManager\SubscribedContent-310093Enabled` and `-338389Enabled` 0 | [19][vdi], [20][hobl] |

(\*) Microsoft describes these switches in **Settings**, but not the names of their values. Look at them
once on your device: **Settings > Bluetooth & devices > Touch**, and **Settings > Time & language >
Typing > Touch keyboard**.

It also makes the account `kiosk`, an ordinary one with a random password, sets the permissions of the
program folder, the logs and the Google key, and starts the kiosk with the task `KioskLauncher`.
If a value is wrong, run it again: that sets everything right.

[autologon]: https://learn.microsoft.com/troubleshoot/windows-server/user-profiles-and-logon/turn-on-automatic-logon
[arso]: https://learn.microsoft.com/windows-server/identity/ad-ds/manage/component-updates/winlogon-automatic-restart-sign-on--arso-
[logon]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-windowslogon
[privacy]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-privacy#disableprivacyexperience
[edge]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-lockdown
[game]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-applicationmanagement#allowgamedvr
[restart]: https://learn.microsoft.com/windows/deployment/update/waas-restart
[powercfg]: https://learn.microsoft.com/windows-hardware/design/device-experiences/powercfg-command-line-options
[cad]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-ctrlaltdel
[regedit]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-shellcommandpromptregedittools
[start]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-startmenu#norun
[explorer]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-windowsexplorer#nowindowshotkeys
[sticky]: https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-stickykeys
[filter]: https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-filterkeys
[toggle]: https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-togglekeys
[saver]: https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-controlpaneldisplay
[fingers]: https://learn.microsoft.com/troubleshoot/windows/win32/finger3or4-touch-interaction-no-longer-works
[touch]: https://support.microsoft.com/windows/hardware/input-devices/enable-and-disable-the-touch-keyboard-in-windows
[vdi]: https://learn.microsoft.com/windows-server/remote/remote-desktop-services/remote-desktop-services-vdi-optimize-configuration
[hobl]: https://github.com/microsoft/HOBL/blob/main/docs/support/docs/HOBL_Prep.md

## Test it at the device

| Do this as `kiosk` | This should happen |
|---|---|
| Swipe in from every edge with one finger; swipe with three and four fingers | Nothing of Windows opens |
| With a keyboard: `Win+L`, `Win+G`, `Win+K`, Shift five times, hold the right Shift, hold Num Lock | Nothing opens |
| With a keyboard: `Ctrl+Alt+Del` | Windows always shows this screen, but without Task Manager, lock and sign-out |
| With a keyboard: the Windows key, `Alt+Tab`, `Alt+F4`, `Ctrl+Esc` | With Keyboard Filter: nothing. Without it people get out of the kiosk |

## For higher security

All of this is optional. Do it in this order, after the kiosk has started by itself once. Every block
of commands needs PowerShell as administrator.

### 1. Firmware

Set a password for the firmware (UEFI) of the PC, turn Secure Boot on, and turn off starting from USB
and from the network. `Confirm-SecureBootUEFI` in PowerShell must then say `True`. Without this
somebody with a USB stick can start their own system.

### 2. BitLocker (not on Home)

Without it, whoever takes the disk can read it: the settings, the Google key and the password of the
account.

Open **Control Panel > System and Security > BitLocker Drive Encryption > Turn on BitLocker**. Save the
recovery key on a USB stick or print it, and keep it away from the kiosk: **without this key you
cannot open the disk after a repair or a firmware update.** Choose to encrypt the entire drive. Then
check, as administrator:

```powershell
manage-bde -status C:
```

It must say **Fully Encrypted** and **Protection On**. On PCs that a company manages, Intune or Active
Directory can keep the keys:
[BitLocker operations guide](https://learn.microsoft.com/windows/security/operating-system-security/data-protection/bitlocker/operations-guide).

### 3. Keyboard Filter (Enterprise, Education, IoT Enterprise)

Needed only if the public can reach a keyboard. Turn it on:

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName Client-KeyboardFilter -All -NoRestart
Restart-Computer
```

The last setting below takes away the keyboard way to the sign-in screen. Try another way in first,
such as Remote Desktop. Then block the shortcuts:

```powershell
$ns = 'root\standardcimv2\embedded'
$block = 'Windows', 'Alt+Tab', 'Alt+F4', 'Alt+Space', 'Ctrl+Esc', 'Shift+Ctrl+Esc', 'Ctrl+Alt+Del'
Get-WmiObject -Namespace $ns -Class WEKF_PredefinedKey |
  Where-Object { $_.Id -in $block -or $_.Id -like '*Win+*' } |
  ForEach-Object { $_.Enabled = 1; $null = $_.Put() }

# Sticky Keys can bypass the filter. Pressing the Windows key five times opens the sign-in
# screen; scan code 0 turns that off.
$settings = @{ ForceOffAccessibility = 'true'; BreakoutKeyScanCode = '0' }
Get-WmiObject -Namespace $ns -Class WEKF_Settings |
  Where-Object { $settings.ContainsKey($_.Name) } |
  ForEach-Object { $_.Value = $settings[$_.Name]; $null = $_.Put() }
Restart-Computer
```

Do not block `Ctrl`, `Alt` or `Shift` alone: the staff shortcut `Ctrl+Alt+Shift+K` needs them. The
filter is off for administrators and in Safe Mode. Undo:
`Disable-WindowsOptionalFeature -Online -FeatureName Client-KeyboardFilter`, then restart. More:
[Keyboard Filter](https://learn.microsoft.com/windows/configuration/keyboard-filter/).

### 4. Updates with a deadline (not on Home)

`setup.ps1` only keeps restarts out of the day. To make sure that updates are not put off for weeks, open
`gpedit.msc` and go to **Computer Configuration > Administrative Templates > Windows Components > Windows
Update > Manage end user experience**. Turn on **Specify deadline for automatic updates and restarts**, for
example 2 days for quality updates and 7 days for feature updates. After the deadline Windows restarts the
PC [at any hour](https://learn.microsoft.com/windows/deployment/update/wufb-compliancedeadlines).

### 5. A new Google key

Use one key for each kiosk and replace it from time to time, or at once if a PC is stolen: make a new key
in Google Cloud, delete `kiosk-credential.json` in the program folder, copy the new file there under the
same name, run `setup.ps1` (with Shell Launcher add `-NoAutoStart`) and restart the PC. When its logs arrive, delete the old key in Google Cloud.

### 6. Shell Launcher (Enterprise, Education, IoT Enterprise): last

It shows the kiosk instead of the desktop of Windows, so there is no desktop to get out to. It starts the
kiosk itself, so first run `setup.ps1` with `-NoAutoStart`. Then turn the feature on:

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName Client-EmbeddedShellLauncher -All -NoRestart
Restart-Computer
```

After the restart:

```powershell
$ErrorActionPreference = 'Stop'
$sid = (Get-LocalUser kiosk).SID.Value
$shell = [wmiclass]'\\localhost\root\standardcimv2\embedded:WESL_UserSetting'
if (Get-CimInstance -Namespace root\standardcimv2\embedded -ClassName WESL_UserSetting | Where-Object Sid -EQ $sid) {
  $null = $shell.RemoveCustomShell($sid)
}
# When the kiosk ends, start it again (0), but do nothing (3) after the staff exit (code 86).
$null = $shell.SetCustomShell($sid, '"C:\Program Files\kiosk\kiosk-launcher.exe"', [int[]]@(86), [int[]]@(3), 0)
$null = $shell.SetDefaultShell('explorer.exe', 0) # everybody else gets the usual desktop
$null = $shell.SetEnabled($true)
if (-not $shell.IsEnabled().Enabled) { throw 'Shell Launcher is not on.' }
Restart-Computer
```

After the staff exit the screen stays empty. Restart the PC and hold **Shift** to sign in as
administrator. Undo:

```powershell
$shell = [wmiclass]'\\localhost\root\standardcimv2\embedded:WESL_UserSetting'
$null = $shell.RemoveCustomShell((Get-LocalUser kiosk).SID.Value)
$null = $shell.SetEnabled($false)
```

Then run `setup.ps1` again and restart. More:
[Shell Launcher](https://learn.microsoft.com/windows/configuration/shell-launcher/).

## A PC that a company manages

`setup.ps1` does not run on a PC that is joined to a domain or to Microsoft Entra ID, because the rules of
the company would work against it. The people who manage the PC can set the values from the tables above
there, for a kiosk account of their own, and use Shell Launcher.

## Only a black screen

1. Wait two minutes: the first start takes longer.
2. Sign in as administrator, see [Getting out](README.md#getting-out).
3. Look for **Microsoft Edge WebView2 Runtime** under **Settings > Apps > Installed apps**. If it is not there,
   [install it](https://developer.microsoft.com/microsoft-edge/webview2/).
4. Look in `C:\ProgramData\kiosk`. If there are no logs in `spool`, the kiosk never started: Smart App Control
   or a virus scanner may block it, see [the guide](README.md#before-you-start). Run `setup.ps1` again.
