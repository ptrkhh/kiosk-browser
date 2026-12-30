# Checks the zip the way a person uses it. Only for a disposable Windows machine: it adds an
# account and writes in Program Files and ProgramData.
#Requires -RunAsAdministrator
param([Parameter(Mandatory)][string]$Zip, [string]$Screenshots = '.')
$ErrorActionPreference = 'Stop'
$folder = "$env:ProgramFiles\kiosk"
$data = "$env:ProgramData\kiosk"
$failed = $false

function Check([string]$Name, [bool]$Ok) {
    if ($Ok) { Write-Host "ok    $Name" } else { Write-Host "FAIL  $Name"; $script:failed = $true }
}
function Wait-For([int]$Seconds, [scriptblock]$Test) {
    foreach ($i in 1..($Seconds * 2)) { if (& $Test) { return $true }; Start-Sleep -Milliseconds 500 }
    return $false
}
function Get-Readers([string]$Path) {
    (Get-Acl -LiteralPath $Path).Access |
        ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } |
        Sort-Object -Unique
}
function Get-Writers([string]$Path) {
    (Get-Acl -LiteralPath $Path).Access | Where-Object { $_.FileSystemRights -band 2 } | # 2: write data
        ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } |
        Sort-Object -Unique
}
function Get-Log { Get-ChildItem "$data\spool\main" -Recurse -Filter *.jsonl -ErrorAction SilentlyContinue | Get-Content }
function Get-PageLoads { @(Select-String -Path $serverLog -SimpleMatch 'GET /home.html' -ErrorAction SilentlyContinue).Count }
function Save-Screen([string]$Name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $size = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = New-Object Drawing.Bitmap $size.Width, $size.Height
    [Drawing.Graphics]::FromImage($image).CopyFromScreen(0, 0, 0, 0, $image.Size)
    $image.Save((Join-Path (Resolve-Path $Screenshots) "$Name.png"))
}

function Click-Screen {
    Add-Type -Namespace Kiosk -Name Mouse -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);'
    [Windows.Forms.Cursor]::Position = '400,500'
    foreach ($flag in 2, 4) { [Kiosk.Mouse]::mouse_event($flag, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80 }
}

# As people do it: unpacked on the drive, where every account may change it, and then moved.
Expand-Archive -LiteralPath $Zip -DestinationPath "$env:SystemDrive\"
Move-Item "$env:SystemDrive\kiosk" $folder
foreach ($exe in 'kiosk-main.exe', 'kiosk-launcher.exe') {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$folder\$exe"))
    Check "$exe runs without the Visual C++ runtime" (-not $text.Contains('VCRUNTIME140'))
}

$site = New-Item -ItemType Directory "$env:TEMP\kiosk-site"
Set-Content "$site\home.html" '<!doctype html><title>home</title><h1>kiosk test page</h1><input autofocus>'
$serverLog = "$env:TEMP\kiosk-site.log"
$server = Start-Process python -PassThru -WindowStyle Hidden -RedirectStandardError $serverLog `
    -ArgumentList "-u -m http.server 8099 --bind 127.0.0.1 --directory `"$site`""

. "$PSScriptRoot\test-setup.ps1"

# --- the kiosk itself ---
(Get-Item "$site\home.html").LastWriteTime = Get-Date # the browser keeps an older page and does not ask for it
$ini = (Get-Content -Raw "$folder\kiosk.ini") -replace '(?m)^url = .*', 'url = http://127.0.0.1:8099/home.html'
# Nobody has touched this machine since it started, so the screen saver would start at once.
$ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 0' | Set-Content "$folder\kiosk.ini"

$loads = Get-PageLoads
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'the kiosk opens the site' (Wait-For 90 { (Get-PageLoads) -gt $loads })
Check 'the log has config.applied' (Wait-For 20 { (Get-Log) -match '"event":"config.applied"' })
Start-Sleep 3
Save-Screen 'site'
$loads = Get-PageLoads
Stop-Process -Name kiosk-main -Force
Check 'the launcher starts the kiosk again' (Wait-For 60 { (Get-PageLoads) -gt $loads })
Stop-Process -Id $launcher.Id -Force
Check 'without the launcher the kiosk ends too' (Wait-For 10 { -not (Get-Process kiosk-main -ErrorAction SilentlyContinue) })

$ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 10' | Set-Content "$folder\kiosk.ini"
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Start-Sleep 20 # no check of the site here: it can come from the cache, or the screen saver can be faster
Save-Screen 'screensaver'
$loads = Get-PageLoads
Click-Screen
Check 'a click ends the screen saver and opens the site' (Wait-For 20 { (Get-PageLoads) -gt $loads })
Start-Sleep 3
Save-Screen 'after-click'
Check 'both videos can be played' (-not ((Get-Log) -match '"event":"media.error"'))
Stop-Process -Id $server.Id -Force
Start-Sleep 5
Stop-Process -Name kiosk-main -Force
Check 'without a connection the offline video plays' (Wait-For 60 { (Get-Log) -match '"event":"net.offline"|"event":"nav.error"' })
Start-Sleep 10
Save-Screen 'offline'
Check 'the offline video can be played' (-not ((Get-Log) -match '"event":"media.error"'))
Stop-Process -Id $launcher.Id -Force
$server = Start-Process python -PassThru -WindowStyle Hidden -RedirectStandardError "$serverLog.2" `
    -ArgumentList "-u -m http.server 8099 --bind 127.0.0.1 --directory `"$site`""

$ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 1' | Set-Content "$folder\kiosk.ini"
$loads = Get-PageLoads
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'a wrong setting is logged' (Wait-For 60 { (Get-Log) -match '"event":"config.error"' })
Start-Sleep 5
Save-Screen 'broken-settings'
Check 'and the site is not opened' ((Get-PageLoads) -eq $loads)
Stop-Process -Id $launcher.Id -Force
Stop-Process -Id $server.Id -Force

if ($failed) { Get-Log | Select-Object -Last 40; exit 1 }
