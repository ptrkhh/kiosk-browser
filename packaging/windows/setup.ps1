<#
Optional. Starts the kiosk when the kiosk account signs in, and lets only that account read
the Google key and the logs. Run it as administrator, and again after adding a key:

  powershell -ExecutionPolicy Bypass -File "C:\Program Files\kiosk\setup.ps1" -Account kiosk

-NoAutoStart   only the permissions, and no start at sign-in: for Shell Launcher
-Remove        stop starting the kiosk at sign-in
#>
#Requires -RunAsAdministrator
param(
    [Parameter(Mandatory)][string]$Account,
    [switch]$NoAutoStart,
    [switch]$Remove
)
$ErrorActionPreference = 'Stop'
$task = 'KioskLauncher'

if ($Remove) {
    Unregister-ScheduledTask -TaskName $task -Confirm:$false
    Write-Host 'The kiosk no longer starts at sign-in.'
    return
}
# Elsewhere, such as C:\kiosk, Windows lets every account change the files.
if (-not $PSScriptRoot.StartsWith("$env:ProgramFiles\", 'OrdinalIgnoreCase')) {
    throw "Copy this folder to $env:ProgramFiles\kiosk first. Here every account could change the kiosk's settings."
}
$sid = ([Security.Principal.NTAccount]$Account).Translate([Security.Principal.SecurityIdentifier]).Value

# Never with /T: icacls follows links, and the kiosk account can put one in the data folder.
function Invoke-Icacls([string]$Path, [string[]]$Arguments) {
    icacls $Path $Arguments /Q | Out-Null
    if ($LASTEXITCODE) { throw "Could not change the permissions of $Path" }
}
# S-1-5-18: Windows itself (SYSTEM). S-1-5-32-544: administrators.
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

# A folder that was moved here still has the permissions of its old place.
Reset-Access $PSScriptRoot
$files = Get-ChildItem -LiteralPath $PSScriptRoot -File
$files | ForEach-Object { Reset-Access $_.FullName }
# Files from the internet are marked as such, and Windows asks before it starts them.
$files | Unblock-File

$data = "$env:ProgramData\kiosk"
New-Item -ItemType Directory -Force $data | Out-Null
Set-Access $data "*${sid}:(OI)(CI)M", '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F'

$key = "$PSScriptRoot\kiosk-credential.json"
if (Test-Path -LiteralPath $key) {
    Set-Access $key "*${sid}:R", '*S-1-5-18:F'
    Write-Host "Only $Account can read the Google key now."
}

if ($NoAutoStart) {
    Get-ScheduledTask | Where-Object TaskName -EQ $task | Unregister-ScheduledTask -Confirm:$false
    return
}
$launcher = [Security.SecurityElement]::Escape("$PSScriptRoot\kiosk-launcher.exe")
$xml = (Get-Content -Raw -LiteralPath "$PSScriptRoot\KioskLauncher.xml").
    Replace('__KIOSK_ACCOUNT_SID__', $sid).Replace('__LAUNCHER_PATH__', $launcher)
Register-ScheduledTask -TaskName $task -Xml $xml -Force | Out-Null
Write-Host "The kiosk starts when $Account signs in."
