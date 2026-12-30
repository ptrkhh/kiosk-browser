# The last part of test-zip.ps1: makes this PC a kiosk with setup.ps1, signs in as the kiosk account
# and puts everything back. It uses the functions and the site of test-zip.ps1.
$system = 'S-1-5-18'; $administrators = 'S-1-5-32-544'
$notes = "$env:ProgramData\kiosk-setup"
$password = 'DefaultPassword'

# What the PC must have afterwards. "PC" is for everybody, "account" only for the kiosk account.
$expected = @'
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | AutoAdminLogon | String 1
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | DefaultUserName | String kiosk
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | DefaultDomainName | String __PC__
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | DefaultPassword | absent
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | AutoLogonCount | absent
PC      | SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon | ForceAutoLogon | absent
PC      | SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System | DisableAutomaticRestartSignOn | DWord 1
PC      | SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System | EnableFirstLogonAnimation | DWord 0
PC      | SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System | HideFastUserSwitching | DWord 1
PC      | SOFTWARE\Policies\Microsoft\Windows\OOBE | DisablePrivacyExperience | DWord 1
PC      | SOFTWARE\Policies\Microsoft\Windows\EdgeUI | AllowEdgeSwipe | DWord 0
PC      | SOFTWARE\Policies\Microsoft\Windows\GameDVR | AllowGameDVR | DWord 0
PC      | SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate | SetActiveHours | DWord 1
PC      | SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate | ActiveHoursStart | DWord 7
PC      | SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate | ActiveHoursEnd | DWord 22
account | Software\Microsoft\Windows\CurrentVersion\Policies\System | DisableTaskMgr | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\System | DisableRegistryTools | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\System | DisableLockWorkstation | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\System | DisableChangePassword | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\Explorer | NoRun | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\Explorer | NoLogoff | DWord 1
account | Software\Microsoft\Windows\CurrentVersion\Policies\Explorer | NoWinKeys | DWord 1
account | Control Panel\Accessibility\StickyKeys | Flags | String 506
account | Control Panel\Accessibility\Keyboard Response | Flags | String 122
account | Control Panel\Accessibility\ToggleKeys | Flags | String 58
account | Software\Policies\Microsoft\Windows\Control Panel\Desktop | ScreenSaveActive | String 0
account | Control Panel\Desktop | TouchGestureSetting | DWord 0
account | Software\Microsoft\TabletTip\1.7 | TouchKeyboardTapInvoke | DWord 0
account | Software\Microsoft\TabletTip\1.7 | EnableDesktopModeAutoInvoke | DWord 0
account | Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement | ScoobeSystemSettingEnabled | DWord 0
account | Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager | SubscribedContent-310093Enabled | DWord 0
account | Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager | SubscribedContent-338389Enabled | DWord 0
'@.Replace('__PC__', $env:COMPUTERNAME) -split '\r?\n' -replace ' +\|', ' |'

function Get-Shown($Key, [string]$Name) {
    if (-not $Key -or $Key.GetValueNames() -notcontains $Name) { return 'absent' }
    return "$($Key.GetValueKind($Name)) $($Key.GetValue($Name))"
}
# The lines of $expected with what the PC and the account have. $File: the registry of an account.
function Get-Lines([string]$File) {
    reg load HKU\kiosk-test $File 2>&1 | Out-Null
    foreach ($line in $expected) {
        $place, $key, $name, $value = $line -split ' \| '
        $root = if ($place -eq 'PC') { 'HKLM:' } else { 'Registry::HKEY_USERS\kiosk-test' }
        "$place | $key | $name | $(Get-Shown (Get-Item "$root\$key" -ErrorAction SilentlyContinue) $name)"
    }
    [gc]::Collect(); [gc]::WaitForPendingFinalizers() # they hold the file open
    reg unload HKU\kiosk-test 2>&1 | Out-Null
    if ($LASTEXITCODE) { throw "Could not close $File" }
}
function Get-Policies {
    foreach ($key in Get-ChildItem -Recurse HKLM:\SOFTWARE\Policies, HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies) {
        foreach ($name in $key.GetValueNames()) { "$key | $name | $(Get-Shown $key $name)" }
    }
}
function Get-OwnSettings {
    $windows = 'HKCU\Software\Microsoft\Windows\CurrentVersion'
    foreach ($key in 'HKCU\Software\Policies', 'HKCU\Control Panel', 'HKCU\Software\Microsoft\TabletTip', "$windows\Policies",
        "$windows\UserProfileEngagement", "$windows\ContentDeliveryManager") { reg query $key /s 2>$null }
}
function Get-Timers {
    foreach ($timer in 'SUB_VIDEO VIDEOIDLE', 'SUB_SLEEP STANDBYIDLE', 'SUB_SLEEP HIBERNATEIDLE') {
        $group, $name = -split $timer
        "$timer $((powercfg /query SCHEME_CURRENT $group $name) -match '^    Current')"
    }
}
function Check-Same([string]$Name, $Before, $After) {
    $difference = Compare-Object @($Before) @($After)
    Check $Name (-not $difference)
    $difference | Out-Host
}
# $said is what it printed. The answers are typed in, one per line.
function Invoke-Setup([string]$Path = $folder, [string[]]$Answers = @()) {
    $Answers | powershell -NoProfile -ExecutionPolicy Bypass -File "$Path\setup.ps1" @args 2>&1 | Tee-Object -Variable lines | Out-Host
    $script:said = $lines -join "`n"
    return $LASTEXITCODE -eq 0
}
# The same way to the secrets of Windows as in setup.ps1.
Invoke-Expression ([regex]::Match((Get-Content -Raw "$folder\setup.ps1"), "(?s)Add-Type -TypeDefinition @'.*?\n'@").Value)

# --- the PC as it is ---
# GitHub's PC signs in by itself too, with a password that everybody can read. The rest of what can
# be there already:
[KioskSetup]::SetSecret($password, 'the old secret')
reg add HKLM\SOFTWARE\Policies\Microsoft\Windows\GameDVR /v AllowGameDVR /t REG_DWORD /d 1 /f | Out-Null
powercfg /change monitor-timeout-ac 15
$newAccount = "$env:SystemDrive\Users\Default\NTUSER.DAT"
$linesBefore = Get-Lines $newAccount
$policiesBefore = Get-Policies; $ownBefore = Get-OwnSettings; $timersBefore = Get-Timers
$iniBefore = (Get-Content -Raw "$PSScriptRoot\..\..\dist-template\kiosk.ini") -replace 'screensaver_seconds = 300', 'screensaver_seconds = 0' # or it can hide the site
[IO.File]::WriteAllText("$folder\kiosk.ini", $iniBefore)
Remove-Item -Recurse $data # the logs until now
$serverLog = "$env:TEMP\kiosk-setup.log"
$server = Start-Process python -PassThru -WindowStyle Hidden -RedirectStandardError $serverLog `
    -ArgumentList "-u -m http.server 8099 --bind 127.0.0.1 --directory `"$site`""

# --- it refuses ---
Copy-Item "$folder\setup.ps1" $env:TEMP
Check 'setup refuses a folder that every account can change' (-not (Invoke-Setup $env:TEMP -Yes))
Check 'setup refuses the account that runs it' (-not (Invoke-Setup -Account $env:USERNAME -Yes) -and $said -match 'is an administrator')
Check 'without a "y" setup changes nothing' (-not (Invoke-Setup -Answers 'n') -and
    -not (Get-LocalUser kiosk -ErrorAction SilentlyContinue) -and -not (Test-Path $notes))

# --- it makes this PC a kiosk ---
# Every account can make this folder before the first run, with a file in it that it can change later.
New-Item -ItemType Directory $notes | Out-Null
Set-Content "$notes\before.json.new" ''
icacls "$notes\before.json.new" /grant '*S-1-5-32-545:M' /Q | Out-Null
Set-Content "$folder\kiosk-credential.json" '{}'
Check 'a moved folder keeps the old permissions' ((Get-Writers $folder) -contains 'S-1-5-11')
Check 'setup asks for the address and the PIN' (Invoke-Setup -Answers 'y', 'example', 'http://127.0.0.1:8099/home.html', '12a4', '4291')
$sid = (Get-LocalUser kiosk).SID.Value
$hive = "$((Get-CimInstance Win32_UserProfile | Where-Object SID -EQ $sid).LocalPath)\NTUSER.DAT"
$ini = Get-Content -Raw "$folder\kiosk.ini"
Check 'and writes them in kiosk.ini' ($ini -ceq ($iniBefore -replace '(?m)^url = [^\r\n]*', 'url = http://127.0.0.1:8099/home.html' -replace ';pin = 4291', 'pin = 4291'))
$secret = [KioskSetup]::GetSecret($password)
Check 'the password is not shown' (-not $said.Contains($secret))
Check 'Windows can sign in with it' ([KioskSetup]::CanSignIn('kiosk', $secret))
Check 'the account is a normal one' ((Get-LocalGroupMember -SID S-1-5-32-545).SID.Value -contains $sid -and
    (Get-LocalGroupMember -SID $administrators).SID.Value -notcontains $sid)
Check-Same 'the settings of Windows are right' $expected (Get-Lines $hive)
Check-Same 'the settings of the administrator are the same as before' $ownBefore (Get-OwnSettings)
Check 'no other rule of the PC is lost' (-not (Compare-Object $policiesBefore (Get-Policies) |
            Where-Object { $_.SideIndicator -eq '<=' -and $_.InputObject -notmatch 'AllowGameDVR' }))
Check 'the screen and the PC stay on' (-not ((Get-Timers) -match 'AC[^:]*: 0x0*[1-9a-f]'))
$notesBefore = Get-FileHash "$notes\before.json"
Check 'only administrators and Windows can open the notes' `
    (-not (Compare-Object (Get-Readers "$notes\before.json") @($system, $administrators)))
Check 'and the new password is not in them' (-not (Select-String -SimpleMatch $secret "$notes\before.json"))
Remove-Item "$folder\kiosk-credential.json"

# --- the kiosk account signs in, on a screen of its own ---
Add-LocalGroupMember -SID S-1-5-32-555 -Member kiosk # may use Remote Desktop
$remote = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
Set-ItemProperty $remote fDenyTSConnections 0
Set-ItemProperty "$remote\WinStations\RDP-Tcp" UserAuthentication 0
reg add 'HKCU\Software\Microsoft\Terminal Server Client' /v AuthenticationLevelOverride /t REG_DWORD /d 0 /f | Out-Null
cmdkey /generic:TERMSRV/127.0.0.2 "/user:$env:COMPUTERNAME\kiosk" "/pass:$secret" | Out-Null
$screen = Start-Process mstsc '/v:127.0.0.2 /w:1000 /h:700' -PassThru
Check 'the kiosk starts when the account signs in' (Wait-For 120 { (Get-PageLoads) -ge 1 })
Check 'as this account' ((Get-Process kiosk-main -IncludeUserName -ErrorAction SilentlyContinue).UserName -eq "$env:COMPUTERNAME\kiosk")
Check 'with the normal priority' ((Get-Process kiosk-launcher, kiosk-main).PriorityClass -join ' ' -eq 'Normal Normal')
Start-Sleep 5
Save-Screen 'signed-in'
Check 'and it can write its logs' (Wait-For 20 { (Get-Log) -match '"event":"config.applied"' })

# --- again, while the kiosk runs ---
Set-Content "$folder\kiosk-credential.json" '{}'
Check 'the second time setup asks nothing' (Invoke-Setup -Yes)
Check 'and leaves kiosk.ini alone' ((Get-Content -Raw "$folder\kiosk.ini") -ceq $ini)
Check 'and the password' ([KioskSetup]::GetSecret($password) -ceq $secret)
Check 'and its notes' ((Get-FileHash "$notes\before.json").Hash -eq $notesBefore.Hash)
Check 'only administrators and Windows can change the programs and settings' `
    (-not (Compare-Object (Get-Writers "$folder\kiosk.ini") @($system, $administrators)) -and
        (Get-Writers $folder) -notcontains 'S-1-5-11')
Check 'only the account and Windows can read the key' `
    (-not (Compare-Object (Get-Readers "$folder\kiosk-credential.json") @($system, $sid)))
Check 'only they and administrators can open the data folder' `
    (-not (Compare-Object (Get-Readers $data) @($system, $sid, $administrators)))
$task = Get-ScheduledTask -TaskName KioskLauncher
Check 'the task starts the launcher' ($task.Actions[0].Execute -eq "$folder\kiosk-launcher.exe")
Check 'at sign-in of the account' ($task.Triggers[0].UserId -match 'kiosk|' + [regex]::Escape($sid))
Check 'setup refuses another account now' (-not (Invoke-Setup -Account other -Yes) -and -not (Get-LocalUser other -ErrorAction SilentlyContinue))
Check 'and does not delete an account that is signed in' (-not (Invoke-Setup -RemoveAccount) -and (Get-LocalUser kiosk))

logoff ((quser kiosk | Select-Object -Last 1) -replace '^\D*kiosk\s+(\S+\s+)??(\d+)\s.*', '$2')
Check 'the kiosk account can sign out' (Wait-For 60 { -not (Test-Path "Registry::HKEY_USERS\$sid") })
Stop-Process -Id $screen.Id -Force -ErrorAction SilentlyContinue
cmdkey /delete:TERMSRV/127.0.0.2 | Out-Null
Check-Same 'after the sign-in the settings are still right' $expected (Get-Lines $hive)
Check 'setup -NoAutoStart deletes the task' ((Invoke-Setup -NoAutoStart -Yes) -and
    -not (Get-ScheduledTask -TaskName KioskLauncher -ErrorAction SilentlyContinue))

# --- what can go wrong ---
$elsewhere = New-Item -ItemType Directory "$env:TEMP\elsewhere"
$readers = Get-Readers $elsewhere
Rename-Item $data kiosk-real
New-Item -ItemType Junction -Path $data -Target $elsewhere | Out-Null
Check 'setup stops if the data folder is a link' (-not (Invoke-Setup -Yes))
Check-Same 'and does not open the folder behind it' $readers (Get-Readers $elsewhere)
cmd /c rmdir $data
Rename-Item "$env:ProgramData\kiosk-real" kiosk

Disable-LocalUser kiosk
Check 'setup stops if the account is switched off' (-not (Invoke-Setup -Yes))
Enable-LocalUser kiosk
Check 'and leaves its password alone' ([KioskSetup]::CanSignIn('kiosk', $secret))
net accounts /lockoutthreshold:3 | Out-Null
foreach ($i in 1..4) { try { [KioskSetup]::CanSignIn('kiosk', 'wrong') | Out-Null } catch { "$_" } }
Check 'setup stops if the account is locked' (-not (Invoke-Setup -Yes))
$locked = [ADSI]"WinNT://$env:COMPUTERNAME/kiosk,user"
$locked.IsAccountLocked = $false; $locked.SetInfo()
net accounts /lockoutthreshold:0 | Out-Null
Check 'and leaves its password alone then too' ([KioskSetup]::CanSignIn('kiosk', $secret))

# Another program, such as a virus scanner, has the registry of the account open for three seconds.
$scanner = Start-Process powershell -PassThru -WindowStyle Hidden '-NoProfile', '-Command',
    'while (-not ($key = [Microsoft.Win32.Registry]::Users.OpenSubKey(''kiosk-setup\Software''))) { Start-Sleep -Milliseconds 5 }; Start-Sleep 3; $key.Close()'
Check 'setup waits until the registry of the account is free' (Invoke-Setup -Yes)
Stop-Process -Id $scanner.Id -Force -ErrorAction SilentlyContinue
reg unload HKU\kiosk-setup 2>&1 | Out-Null # is still there if it did not wait

# --- undo ---
$open = [IO.File]::Open("$notes\before.json", 'Open', 'Read', 'Read')
Check 'setup -Remove stops if it cannot delete its notes' (-not (Invoke-Setup -Remove))
$open.Close()
Check 'setup -Remove' (Invoke-Setup -Remove)
Check 'deletes the task' (-not (Get-ScheduledTask -TaskName KioskLauncher -ErrorAction SilentlyContinue))
Check-Same 'puts back what it changed' $linesBefore (Get-Lines $hive)
Check-Same 'and nothing else is different' $policiesBefore (Get-Policies)
Check-Same 'and the screen and the PC sleep as before' $timersBefore (Get-Timers)
Check 'and the old secret' ([KioskSetup]::GetSecret($password) -ceq 'the old secret' -and -not [KioskSetup]::GetSecret('L$KioskSetupBefore'))
Check 'and deletes its notes, but not the account' (-not (Test-Path $notes) -and (Get-LocalUser kiosk))
Check 'setup -RemoveAccount deletes the account and its files' ((Invoke-Setup -RemoveAccount) -and
    -not (Get-LocalUser kiosk -ErrorAction SilentlyContinue) -and -not (Test-Path (Split-Path $hive)))

# An account that was there before.
powershell -NoProfile -Command 'New-LocalUser -Name kiosktest -NoPassword' | Out-Null
net user kiosktest By-hand-1 | Out-Null
[KioskSetup]::SetSecret($password, 'By-hand-1')
Check 'setup promises no new password if Windows signs in with the account already' `
    (-not (Invoke-Setup -Account kiosktest -Answers 'n') -and $said -match 'makes the PC a kiosk' -and $said -notmatch 'new password')
[KioskSetup]::SetSecret($password, 'the old secret')
Check 'setup takes an account that is there' ((Invoke-Setup -Account kiosktest -Yes) -and
    [KioskSetup]::CanSignIn('kiosktest', [KioskSetup]::GetSecret($password)))
Check 'and never deletes it' ((Invoke-Setup -RemoveAccount) -and (Get-LocalUser kiosktest))
[KioskSetup]::SetSecret($password, $null)
Remove-Item "$folder\kiosk-credential.json"
Check 'an administrator can delete the key' (-not (Test-Path "$folder\kiosk-credential.json"))
Stop-Process -Id $server.Id -Force
