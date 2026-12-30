<#
Makes this PC a kiosk, or a normal PC again with -Remove. Run it as administrator:

  powershell -ExecutionPolicy Bypass -File "C:\Program Files\kiosk\setup.ps1"

It asks only for what is missing, so run it again after an update or for a new Google key.

-Account NAME    the Windows account that shows the kiosk; it is made if there is none
-NoAutoStart     do not start the kiosk at sign-in: for Shell Launcher, which does that itself
-Yes             do not ask before the start
-Remove          put every setting of Windows back as it was
-RemoveAccount   the same, and delete the account with its files if this script made it
#>
#Requires -RunAsAdministrator
param(
    [string]$Account = 'kiosk',
    [switch]$NoAutoStart,
    [switch]$Yes,
    [switch]$Remove,
    [switch]$RemoveAccount
)
$ErrorActionPreference = 'Stop'
$task = 'KioskLauncher'
$madeHere = 'Made by the setup of the kiosk'
$system = 'S-1-5-18'; $administrators = 'S-1-5-32-544'; $users = 'S-1-5-32-545'
# Not in the data folder of the kiosk: its account may write there.
$notes = "$env:ProgramData\kiosk-setup"
$notesFile = "$notes\before.json"

# --- what it changes: place, key, name, value ($null: delete it). lockdown.md has the sources. ---
$windows = 'Software\Microsoft\Windows\CurrentVersion'
$policies = 'Software\Policies\Microsoft\Windows'
$signIn = 'Software\Microsoft\Windows NT\CurrentVersion\Winlogon'
$changes = @(
    # Sign in by itself. The password is not here, see Set-Secret.
    @('PC', $signIn, 'AutoAdminLogon', '1'),
    @('PC', $signIn, 'DefaultUserName', $Account),
    @('PC', $signIn, 'DefaultDomainName', $env:COMPUTERNAME),
    @('PC', $signIn, 'DefaultPassword', $null),
    @('PC', $signIn, 'AutoLogonCount', $null), # counts down, then the automatic sign-in ends
    @('PC', $signIn, 'ForceAutoLogon', $null), # would sign in again when staff sign out
    # After an update Windows would sign in and lock the screen, and nobody knows the password.
    @('PC', "$windows\Policies\System", 'DisableAutomaticRestartSignOn', 1),
    # Nothing to answer at the first sign-in or after an update.
    @('PC', "$windows\Policies\System", 'EnableFirstLogonAnimation', 0),
    @('PC', "$policies\OOBE", 'DisablePrivacyExperience', 1),
    # No "Switch user" next to "Sign out": the kiosk would go on behind the sign-in screen.
    @('PC', "$windows\Policies\System", 'HideFastUserSwitching', 1),
    @('PC', "$policies\EdgeUI", 'AllowEdgeSwipe', 0),
    @('PC', "$policies\GameDVR", 'AllowGameDVR', 0),
    # Restarts for updates only between these hours.
    @('PC', "$policies\WindowsUpdate", 'SetActiveHours', 1),
    @('PC', "$policies\WindowsUpdate", 'ActiveHoursStart', 7),
    @('PC', "$policies\WindowsUpdate", 'ActiveHoursEnd', 22),

    @('account', "$windows\Policies\System", 'DisableTaskMgr', 1),
    @('account', "$windows\Policies\System", 'DisableRegistryTools', 1),
    @('account', "$windows\Policies\System", 'DisableLockWorkstation', 1),
    @('account', "$windows\Policies\System", 'DisableChangePassword', 1),
    @('account', "$windows\Policies\Explorer", 'NoRun', 1),
    @('account', "$windows\Policies\Explorer", 'NoLogoff', 1),
    @('account', "$windows\Policies\Explorer", 'NoWinKeys', 1),
    # Sticky Keys, Filter Keys and Toggle Keys: off, and no shortcut that turns them on.
    @('account', 'Control Panel\Accessibility\StickyKeys', 'Flags', '506'),
    @('account', 'Control Panel\Accessibility\Keyboard Response', 'Flags', '122'),
    @('account', 'Control Panel\Accessibility\ToggleKeys', 'Flags', '58'),
    @('account', "$policies\Control Panel\Desktop", 'ScreenSaveActive', '0'),
    # Swipes with three and four fingers.
    @('account', 'Control Panel\Desktop', 'TouchGestureSetting', 0),
    # The touch keyboard of Windows, in Windows 11 and in Windows 10: the kiosk has its own.
    @('account', 'Software\Microsoft\TabletTip\1.7', 'TouchKeyboardTapInvoke', 0),
    @('account', 'Software\Microsoft\TabletTip\1.7', 'EnableDesktopModeAutoInvoke', 0),
    # "Let's finish setting up your PC", the welcome page after an update, and tips.
    @('account', "$windows\UserProfileEngagement", 'ScoobeSystemSettingEnabled', 0),
    @('account', "$windows\ContentDeliveryManager", 'SubscribedContent-310093Enabled', 0),
    @('account', "$windows\ContentDeliveryManager", 'SubscribedContent-338389Enabled', 0)
)
# No dark screen and no sleep while the PC is plugged in.
$timers = 'SUB_VIDEO VIDEOIDLE', 'SUB_SLEEP STANDBYIDLE', 'SUB_SLEEP HIBERNATEIDLE'

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class KioskSetup {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct LsaString {
        public ushort Length, MaximumLength;
        public string Buffer;
        public LsaString(string text) {
            Buffer = text;
            Length = (ushort)(text.Length * 2);
            MaximumLength = (ushort)(Length + 2);
        }
    }

    [DllImport("advapi32")] static extern uint LsaOpenPolicy(IntPtr pc, byte[] attributes, uint access, out IntPtr policy);
    [DllImport("advapi32")] static extern uint LsaStorePrivateData(IntPtr policy, [In] LsaString[] name, [In] LsaString[] value);
    [DllImport("advapi32")] static extern uint LsaRetrievePrivateData(IntPtr policy, [In] LsaString[] name, out IntPtr value);
    [DllImport("advapi32")] static extern uint LsaFreeMemory(IntPtr memory);
    [DllImport("advapi32")] static extern uint LsaClose(IntPtr policy);
    [DllImport("advapi32")] static extern int LsaNtStatusToWinError(uint status);
    [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool LogonUser(string user, string pc, string password, int type, int provider, out IntPtr token);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("userenv", CharSet = CharSet.Unicode, PreserveSig = false)]
    static extern void CreateProfile(string sid, string user, StringBuilder path, uint length);

    static void Check(uint status) {
        if (status != 0) throw new Win32Exception(LsaNtStatusToWinError(status));
    }
    static IntPtr Open() {
        IntPtr policy;
        Check(LsaOpenPolicy(IntPtr.Zero, new byte[48], 0x24, out policy)); // read and create secrets
        return policy;
    }
    static LsaString[] Text(string text) { return text == null ? null : new[] { new LsaString(text) }; }

    // Windows keeps these encrypted. null deletes one.
    public static void SetSecret(string name, string value) {
        IntPtr policy = Open();
        try {
            uint status = LsaStorePrivateData(policy, Text(name), Text(value));
            if (value != null || status != 0xC0000034) Check(status); // 0xC0000034: there is none
        } finally { LsaClose(policy); }
    }
    public static string GetSecret(string name) {
        IntPtr policy = Open(), value;
        try {
            uint status = LsaRetrievePrivateData(policy, Text(name), out value);
            if (status == 0xC0000034) return null;
            Check(status);
            try {
                return Marshal.PtrToStringUni(Marshal.ReadIntPtr(value, IntPtr.Size), Marshal.ReadInt16(value) / 2);
            } finally { LsaFreeMemory(value); }
        } finally { LsaClose(policy); }
    }
    // The same kind of sign-in as at the screen. An account that is locked says nothing about the password.
    public static bool CanSignIn(string user, string password) {
        IntPtr token;
        if (!LogonUser(user, ".", password, 2, 0, out token)) {
            int error = Marshal.GetLastWin32Error();
            if (error == 1326) return false; // wrong password
            throw new Exception("Windows does not let " + user + " sign in. " + new Win32Exception(error).Message);
        }
        CloseHandle(token);
        return true;
    }
    public static void MakeProfile(string sid, string user) {
        CreateProfile(sid, user, new StringBuilder(260), 260);
    }
}
'@

# --- permissions of files ---
# Never with /T: icacls follows links, and the kiosk account can put one in the data folder.
function Invoke-Icacls([string]$Path, [string[]]$Arguments) {
    icacls $Path $Arguments /Q | Out-Null
    if ($LASTEXITCODE) { throw "Could not change the permissions of $Path" }
}
function Reset-Access([string]$Path) {
    # Administrators own it from here on. icacls cannot do this for a key that is locked already.
    takeown /F $Path /A | Out-Null
    if ($LASTEXITCODE) { throw "Could not change the owner of $Path" }
    Invoke-Icacls $Path '/reset'
}
function Set-Access([string]$Path, [string[]]$Grants) {
    Reset-Access $Path
    Invoke-Icacls $Path (@('/inheritance:r', '/grant:r') + $Grants)
}

# --- the registry ---
# Runs $Do with the registry of the account in $registry. It is only there while the account is
# signed in, else it is a file.
function Use-Registry([string]$Sid, [scriptblock]$Do) {
    $profileFolder = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$Sid" `
            -ErrorAction SilentlyContinue).ProfileImagePath
    $registry = @{ PC = [Microsoft.Win32.Registry]::LocalMachine }
    $signedIn = Test-Path "Registry::HKEY_USERS\$Sid"
    $name = if ($signedIn) { $Sid } else { 'kiosk-setup' }
    if ($profileFolder -and -not $signedIn) {
        reg load "HKU\$name" "$profileFolder\NTUSER.DAT" | Out-Null
        if ($LASTEXITCODE) { throw "Could not open the settings of the account in $profileFolder" }
    }
    try {
        if ($profileFolder) { $registry.account = [Microsoft.Win32.Registry]::Users.OpenSubKey($name, $true) }
        & $Do
    } finally {
        if ($registry.account) { $registry.account.Close() }
        if ($profileFolder -and -not $signedIn) {
            # A virus scanner can have it open for a moment.
            foreach ($i in 1..20) {
                cmd /c "reg unload HKU\$name >nul 2>&1" # in PowerShell its message would end the script
                if (-not $LASTEXITCODE) { break }
                Start-Sleep -Milliseconds 500
            }
            if ($LASTEXITCODE) { throw 'Could not close the settings of the account. Restart the PC and run this again.' }
        }
    }
}
function Get-RegistryValue($Root, [string]$Key, [string]$Name) {
    $found = @{ Kind = $null; Value = $null }
    $open = $Root.OpenSubKey($Key)
    if ($open) {
        if ($open.GetValueNames() -contains $Name) {
            $found.Kind = "$($open.GetValueKind($Name))"
            $found.Value = $open.GetValue($Name, $null, 'DoNotExpandEnvironmentNames')
        }
        $open.Close()
    }
    return $found
}
function Set-RegistryValue($Root, [string]$Key, [string]$Name, [string]$Kind, $Value) {
    if ($Kind) {
        $open = $Root.CreateSubKey($Key)
        $open.SetValue($Name, $Value, $Kind)
    } else {
        $open = $Root.OpenSubKey($Key, $true)
        if ($open) { $open.DeleteValue($Name, $false) }
    }
    if ($open) { $open.Close() }
}

# How everything was before the first run.
$before = $null
if (Test-Path -LiteralPath $notesFile) {
    # Every account can make a folder there, and what is in this file goes into the registry.
    if ((Get-Acl -LiteralPath $notesFile).GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $administrators) {
        throw "$notesFile is not from an administrator. Delete it."
    }
    $before = Get-Content -Raw -LiteralPath $notesFile -Encoding UTF8 | ConvertFrom-Json
}

if ($Remove -or $RemoveAccount) {
    if ($before) { $Account = $before.Account }
    $user = Get-LocalUser | Where-Object Name -EQ $Account
    if ($RemoveAccount -and $user -and (Test-Path "Registry::HKEY_USERS\$($user.SID)")) {
        throw "$Account is signed in. Sign it out, then run this again."
    }
    Get-ScheduledTask | Where-Object TaskName -EQ $task | Unregister-ScheduledTask -Confirm:$false
    if ($before) {
        Use-Registry $before.Sid {
            foreach ($old in $before.Values) {
                if ($registry[$old.Place]) { Set-RegistryValue $registry[$old.Place] $old.Key $old.Name $old.Kind $old.Value }
            }
        }
        foreach ($old in $before.Timers) {
            $group, $name = -split $old.Timer
            powercfg /setacvalueindex $old.Plan $group $name $old.Seconds
        }
        powercfg /setactive SCHEME_CURRENT
        [KioskSetup]::SetSecret('DefaultPassword', [KioskSetup]::GetSecret('L$KioskSetupBefore'))
        if ($user) { $user | Set-LocalUser -PasswordNeverExpires $before.PasswordNeverExpires }
        Remove-Item -Recurse -LiteralPath $notes
        [KioskSetup]::SetSecret('L$KioskSetupBefore', $null) # last: while the notes are there, this can run again
    }
    Write-Host 'The kiosk no longer starts, and the settings of Windows are as they were before.'
    if ($RemoveAccount -and $user -and $user.Description -eq $madeHere) {
        Get-CimInstance Win32_UserProfile | Where-Object SID -EQ $user.SID.Value | Remove-CimInstance
        $user | Remove-LocalUser
        Write-Host "The account $Account and its files are deleted."
    } elseif ($user -and $before) {
        Write-Host "The account $Account and its files stay. To give it a password that you know: net user `"$Account`" *"
    }
    Write-Host 'Restart the PC now.'
    return
}

# --- may it run here? ---
# Elsewhere, such as C:\kiosk, Windows lets every account change the files.
if (-not $PSScriptRoot.StartsWith("$env:ProgramFiles\", 'OrdinalIgnoreCase')) {
    throw "Copy this folder to $env:ProgramFiles\kiosk first. Here every account could change the kiosk's settings."
}
if ((Get-CimInstance Win32_ComputerSystem).PartOfDomain -or (dsregcmd /status) -match 'AzureAdJoined\s*:\s*YES') {
    throw ('This PC belongs to a domain or to Microsoft Entra ID, whose rules would work against these settings. ' +
        'Ask the people who manage it to make them there. lockdown.md has the list.')
}
$user = Get-LocalUser | Where-Object Name -EQ $Account
if ($user) {
    $groups = ([ADSI]"WinNT://$env:COMPUTERNAME/$Account,user").Invoke('Groups') |
        ForEach-Object { (New-Object Security.Principal.SecurityIdentifier (([ADSI]$_).objectSid.Value, 0)).Value }
    if ($groups -contains $administrators) {
        throw "$Account is an administrator, so the kiosk could change everything. Choose another name with -Account."
    }
    if ($user.PrincipalSource -eq 'MicrosoftAccount') {
        throw "$Account signs in with a Microsoft account. Choose another name with -Account."
    }
}
if ($before -and $before.Sid -ne "$($user.SID)") {
    throw "This PC is set up for the account $($before.Account) already. Use that one, or run this with -Remove first."
}
if ($user -and -not $user.Enabled) { throw "The account $Account is switched off. Switch it on, or choose another name with -Account." }
$password = [KioskSetup]::GetSecret('DefaultPassword')
# A password that works stays: a new one costs the kiosk the logins that it has saved.
$keepPassword = $user -and $password -and [KioskSetup]::CanSignIn($Account, $password)
if (Test-Path -LiteralPath "$PSScriptRoot\kiosk-config.json") {
    throw 'kiosk-config.json is not used any more. Move its settings to kiosk.ini and delete it.'
}

if (-not $Yes) {
    Write-Host 'This makes the PC a kiosk:'
    if (-not $user) {
        Write-Host "- It makes the Windows account $Account, with a password that nobody needs to know."
    } elseif (-not $keepPassword) {
        Write-Host "- The Windows account $Account gets a new password that nobody needs to know."
    }
    Write-Host "- Windows signs in as $Account by itself$(if (-not $NoAutoStart) { ' and opens the kiosk' })."
    Write-Host "- $Account can no longer use the Windows key, the Task Manager and some other ways out of the kiosk."
    Write-Host '- For everybody: no swipes from the edge of the screen, no sleep while the PC is plugged in,'
    Write-Host '  and restarts for updates only between 22:00 and 7:00.'
    Write-Host 'The same command with -Remove puts everything back.'
    if ((Read-Host 'Go on? [y/N]') -ne 'y') { exit 1 }
}

# --- kiosk.ini ---
$ini = "$PSScriptRoot\kiosk.ini"
$settings = [IO.File]::ReadAllText($ini)
function Test-Setting([string]$Name) { # the line is there and has a value
    return $settings -match "(?m)^[ \t]*$Name[ \t]*=[ \t]*[^\s;#]"
}
# Instead of the line, or of the first one that is switched off, or at the end.
function Add-Setting([string]$Name, [string]$Value) {
    foreach ($start in '', ';') {
        $line = [regex]"(?m)^$start[ \t]*$Name[ \t]*=[^\r\n]*"
        if ($line.IsMatch($settings)) {
            return $line.Replace($settings, "$Name = " + $Value.Replace('$', '$$'), 1)
        }
    }
    return $settings.TrimEnd() + "`r`n$Name = $Value`r`n"
}
while (-not (Test-Setting 'url') -or $settings -match '(?m)^[ \t]*url[ \t]*=[ \t]*https://example\.com/[ \t]*\r?$') {
    $answer = (Read-Host 'Address of the site, with https:// in front').Trim()
    if ($answer -match '^https?://.') { $settings = Add-Setting 'url' $answer } else { Write-Host 'That is not an address.' }
}
$settings = $settings -replace '(?m)^[ \t]*pin_hash[ \t]*=[^\n]*\n?' # from 0.2.0; the PIN itself is not in it
while (-not (Test-Setting 'pin')) {
    $answer = (Read-Host 'PIN for the staff exit, only digits (empty: the kiosk has no exit)').Trim()
    if (-not $answer) { break }
    if ($answer -match '^[0-9]+$') { $settings = Add-Setting 'pin' $answer } else { Write-Host 'That is not a PIN.' }
}
if ($settings -cne [IO.File]::ReadAllText($ini)) { [IO.File]::WriteAllText($ini, $settings) }

# --- the account ---
$newPassword = $null
$neverExpired = -not $user -or -not $user.PasswordExpires
if (-not $keepPassword) {
    $random = New-Object byte[] 24
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($random)
    $newPassword = [Convert]::ToBase64String($random) + 'aA1!'
    $secure = (New-Object Net.NetworkCredential '', $newPassword).SecurePassword
    if ($user) {
        $user | Set-LocalUser -Password $secure
    } else {
        $user = New-LocalUser -Name $Account -Password $secure -Description $madeHere
        Add-LocalGroupMember -SID $users -Member $user
    }
    if (-not [KioskSetup]::CanSignIn($Account, $newPassword)) {
        throw "Windows does not take the new password of $Account."
    }
}
$user | Set-LocalUser -PasswordNeverExpires $true
$sid = $user.SID.Value
if (-not (Test-Path "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid")) {
    [KioskSetup]::MakeProfile($sid, $Account)
}

# --- permissions ---
# A folder that was moved here still has the permissions of its old place.
Reset-Access $PSScriptRoot
$files = Get-ChildItem -LiteralPath $PSScriptRoot -File
$files | ForEach-Object { Reset-Access $_.FullName }
# Files from the internet are marked as such, and Windows asks before it starts them.
$files | Unblock-File

$data = "$env:ProgramData\kiosk"
# The kiosk account can put a link to another folder here. Nothing behind it may change.
if ((New-Item -ItemType Directory -Force $data).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "$data is a link to another folder. Delete it, then run this again."
}
Set-Access $data "*${sid}:(OI)(CI)M", "*${system}:(OI)(CI)F", "*${administrators}:(OI)(CI)F"

$key = "$PSScriptRoot\kiosk-credential.json"
if (Test-Path -LiteralPath $key) {
    Set-Access $key "*${sid}:R", "*${system}:F"
    Write-Host "Only $Account can read the Google key now."
}

# --- Windows: first write down how it is, then change it ---
if (-not $before) {
    # Every account can make this folder. rd does not follow links.
    if (Test-Path -LiteralPath $notes) { cmd /c "rd /s /q `"$notes`"" }
    New-Item -ItemType Directory $notes | Out-Null
    Set-Access $notes "*${system}:(OI)(CI)F", "*${administrators}:(OI)(CI)F"
    # The password of an automatic sign-in that was there before stays a secret of Windows.
    [KioskSetup]::SetSecret('L$KioskSetupBefore', $password)
    $before = [pscustomobject]@{
        Account = $Account; Sid = $sid; PasswordNeverExpires = $neverExpired; Values = @(); Timers = @()
    }
}
$plan = [regex]::Match((powercfg /getactivescheme), '[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}').Value
foreach ($timer in $timers) {
    $group, $name = -split $timer
    # The last two numbers are the seconds on mains power and on battery, in every language.
    $seconds = [regex]::Matches((powercfg /query $plan $group $name), '0x[0-9a-f]{8}') | Select-Object -Last 2
    if ($seconds -and -not ($before.Timers | Where-Object { $_.Plan -eq $plan -and $_.Timer -eq $timer })) {
        $before.Timers += [pscustomobject]@{ Plan = $plan; Timer = $timer; Seconds = [int]$seconds[0].Value }
    }
}
Use-Registry $sid {
    # Hours that somebody chose for this PC stay.
    if ((Get-RegistryValue $registry.PC "$policies\WindowsUpdate" 'SetActiveHours').Value -eq 1) {
        $changes = $changes | Where-Object { $_[1] -ne "$policies\WindowsUpdate" }
    }
    foreach ($change in $changes) {
        $place, $key, $name, $value = $change
        if (-not ($before.Values | Where-Object { $_.Place -eq $place -and $_.Key -eq $key -and $_.Name -eq $name })) {
            $old = Get-RegistryValue $registry[$place] $key $name
            $before.Values += [pscustomobject]@{ Place = $place; Key = $key; Name = $name; Kind = $old.Kind; Value = $old.Value }
        }
    }
    # In two steps, so that a power cut cannot leave half a file.
    $before | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$notesFile.new" -Encoding UTF8
    takeown /F "$notesFile.new" /A | Out-Null
    if ($LASTEXITCODE) { throw "Could not change the owner of $notesFile.new" }
    Move-Item -Force -LiteralPath "$notesFile.new" $notesFile

    foreach ($change in $changes) {
        $place, $key, $name, $value = $change
        $kind = if ($value -is [string]) { 'String' } elseif ($null -ne $value) { 'DWord' }
        Set-RegistryValue $registry[$place] $key $name $kind $value
    }
}
foreach ($timer in $before.Timers) {
    $group, $name = -split $timer.Timer
    powercfg /setacvalueindex $timer.Plan $group $name 0
}
powercfg /setactive SCHEME_CURRENT
if ($newPassword) { [KioskSetup]::SetSecret('DefaultPassword', $newPassword) }

# --- the start of the kiosk ---
if ($NoAutoStart) {
    Get-ScheduledTask | Where-Object TaskName -EQ $task | Unregister-ScheduledTask -Confirm:$false
} else {
    $launcher = [Security.SecurityElement]::Escape("$PSScriptRoot\kiosk-launcher.exe")
    $xml = (Get-Content -Raw -LiteralPath "$PSScriptRoot\KioskLauncher.xml").
        Replace('__KIOSK_ACCOUNT_SID__', $sid).Replace('__LAUNCHER_PATH__', $launcher)
    Register-ScheduledTask -TaskName $task -Xml $xml -Force | Out-Null
}
# 1: it is on. 2: Windows still decides whether to turn it on.
$smartAppControl = (Get-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy -ErrorAction SilentlyContinue).VerifiedAndReputablePolicyState
if ($smartAppControl -in 1, 2) {
    Write-Warning ('Smart App Control of Windows can block the kiosk, because its programs are not signed. Turn it off in ' +
        'Windows Security > App & browser control > Smart App Control settings.')
}
Write-Host 'Done. Restart the PC now.'
