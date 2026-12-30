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
function Invoke-Setup([string]$Path) {
    powershell -NoProfile -ExecutionPolicy Bypass -File "$Path\setup.ps1" -Account kiosktest @args 2>&1 | Out-Host
    return $LASTEXITCODE -eq 0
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

# --- setup.ps1 ---
$sid = powershell -NoProfile -Command '(New-LocalUser -Name kiosktest -NoPassword).SID.Value'
$system = 'S-1-5-18'; $administrators = 'S-1-5-32-544'
Copy-Item "$folder\setup.ps1" $env:TEMP
Check 'setup refuses a folder that every account can change' (-not (Invoke-Setup $env:TEMP))
Set-Content "$folder\kiosk-credential.json" '{}'
$settings = Get-FileHash "$folder\kiosk.ini"
Check 'a moved folder keeps the old permissions' ((Get-Writers $folder) -contains 'S-1-5-11')
foreach ($run in 'first', 'second') {
    Check "$run setup run" (Invoke-Setup $folder)
    Check "$run run: only administrators and Windows can change the programs and settings" `
        (-not (Compare-Object (Get-Writers "$folder\kiosk.ini") @($system, $administrators)) -and
            (Get-Writers $folder) -notcontains 'S-1-5-11')
    $task = Get-ScheduledTask -TaskName KioskLauncher
    Check "$run run: the task starts the launcher" ($task.Actions[0].Execute -eq "$folder\kiosk-launcher.exe")
    Check "$run run: at sign-in of the account" ($task.Triggers[0].UserId -match 'kiosktest|' + [regex]::Escape($sid))
    Check "$run run: only the account and SYSTEM can read the key" `
        (-not (Compare-Object (Get-Readers "$folder\kiosk-credential.json") @($system, $sid)))
    Check "$run run: only they and administrators can open the data folder" `
        (-not (Compare-Object (Get-Readers $data) @($system, $sid, $administrators)))
}
Check 'setup leaves kiosk.ini alone' ((Get-FileHash "$folder\kiosk.ini").Hash -eq $settings.Hash)
Invoke-Setup $folder -NoAutoStart | Out-Null
Check 'setup -NoAutoStart deletes the task' (-not (Get-ScheduledTask -TaskName KioskLauncher -ErrorAction SilentlyContinue))
Invoke-Setup $folder | Out-Null
Invoke-Setup $folder -Remove | Out-Null
Check 'setup -Remove deletes the task' (-not (Get-ScheduledTask -TaskName KioskLauncher -ErrorAction SilentlyContinue))
Remove-Item "$folder\kiosk-credential.json"
Check 'an administrator can delete the key' (-not (Test-Path "$folder\kiosk-credential.json"))

# --- the kiosk itself ---
$site = New-Item -ItemType Directory "$env:TEMP\kiosk-site"
Set-Content "$site\home.html" '<!doctype html><title>home</title><h1>kiosk test page</h1><input autofocus>'
$serverLog = "$env:TEMP\kiosk-site.log"
$server = Start-Process python -PassThru -WindowStyle Hidden -RedirectStandardError $serverLog `
    -ArgumentList "-u -m http.server 8099 --bind 127.0.0.1 --directory `"$site`""
$ini = (Get-Content -Raw "$folder\kiosk.ini") -replace '(?m)^url = .*', 'url = http://127.0.0.1:8099/home.html'
# Nobody has touched this machine since it started, so the screen saver would start at once.
$ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 0' | Set-Content "$folder\kiosk.ini"

$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'the kiosk opens the site' (Wait-For 90 { (Get-PageLoads) -ge 1 })
Check 'the log has config.applied' (Wait-For 20 { (Get-Log) -match '"event":"config.applied"' })
Start-Sleep 3
Save-Screen 'site'
Stop-Process -Name kiosk-main -Force
Check 'the launcher starts the kiosk again' (Wait-For 60 { (Get-PageLoads) -ge 2 })
Stop-Process -Id $launcher.Id -Force
Check 'without the launcher the kiosk ends too' (Wait-For 10 { -not (Get-Process kiosk-main -ErrorAction SilentlyContinue) })

$ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 15' | Set-Content "$folder\kiosk.ini"
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Start-Sleep 20 # no check of the site here: it can come from the cache, or the screen saver can be faster
Save-Screen 'screensaver'
$loads = Get-PageLoads
Click-Screen
Check 'a click ends the screen saver and opens the site' (Wait-For 20 { (Get-PageLoads) -gt $loads })
Start-Sleep 3
Save-Screen 'after-click'
Check 'both videos can be played' (-not ((Get-Log) -match '"event":"media.error"'))
Stop-Process -Id $launcher.Id -Force
Start-Sleep 3

# --- ways out of the kiosk, and what a visitor leaves behind: every click does the next step ---
Set-Content "$site\door.html" @'
<!doctype html><title>door</title><h1>door</h1><input id="field">
<script>
const tell = (what) => fetch(`/tell?${what}&${Math.random()}`);
tell(`open,name=${window.name},cookie=${document.cookie}.`);
const steps = [
  () => { const input = document.createElement('input'); input.type = 'file'; input.click(); },
  () => showOpenFilePicker(), () => showSaveFilePicker(), () => showDirectoryPicker(),
  () => open('file:///C:/Windows/'),
  () => {
    new Image().src = 'http://xn--a.localhost:8099/picture.png';
    location = 'http://xn--a.localhost:8099/escaped.html';
  },
  () => {
    const frame = document.body.appendChild(document.createElement('iframe'));
    frame.src = 'http://localhost:8099/frame.html'; // for the browser that is another site
    frame.style = 'position:fixed;inset:0;width:100%;height:100%;border:0';
    onmessage = () => frame.remove();
  },
  () => {
    window.name = document.cookie = 'alice';
    field.value = 'alice';
    onbeforeunload = (event) => { event.preventDefault(); event.returnValue = 'stay?'; };
  },
];
addEventListener('click', () => { tell('step'); steps.shift()(); });
</script>
'@
Set-Content "$site\frame.html" @'
<!doctype html><input type="file" style="position:fixed;inset:0;width:100%;height:100%">
<script>
const tell = (what) => fetch(`/tell?${what}&${Math.random()}`);
tell('frame');
onclick = () => { tell('click-in-frame'); setTimeout(() => { parent.postMessage('done', '*'); }, 5000); };
</script>
'@
Add-Type -Namespace Kiosk -Name Windows -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string type, string title);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
'@
function Get-Dialogs {
    $count = 0; $window = [IntPtr]::Zero
    while (($window = [Kiosk.Windows]::FindWindowEx(0, $window, '#32770', [NullString]::Value)) -ne [IntPtr]::Zero) {
        if ([Kiosk.Windows]::IsWindowVisible($window)) { $count++ }
    }
    $count
}
function Get-Hits([string]$Text) { @(Select-String -Path $serverLog -SimpleMatch $Text).Count }

$ini -replace 'home\.html', 'door.html' -replace 'screensaver_seconds = 300', 'screensaver_seconds = 0' `
    -replace 'idle_reset_seconds = 180', "idle_reset_seconds = 20`nallowlist = http://127.0.0.1:8099/ http://localhost:8099/" |
    Set-Content "$folder\kiosk.ini"
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'the page with the ways out opens' (Wait-For 60 { (Get-Hits '/tell?open') -ge 1 })
Start-Sleep 3
$dialogs = Get-Dialogs
$steps = 'an upload button', 'the file picker', 'the save picker', 'the folder picker', 'a link to the PC''s files', 'an unreadable address'
foreach ($i in 1..6) {
    Click-Screen
    Check "click $i reaches the page" (Wait-For 5 { (Get-Hits '/tell?step') -eq $i })
    Start-Sleep 2
    Save-Screen "door-$i"
    Check "$($steps[$i - 1]) opens no window" ((Get-Dialogs) -eq $dialogs)
    if ((Get-Dialogs) -ne $dialogs) { [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 1 }
}
Check 'nothing came from the unreadable address' ((Get-Hits 'escaped.html') + (Get-Hits 'picture.png') -eq 0)
Click-Screen
Check 'a frame from another site opens' (Wait-For 10 { (Get-Hits '/tell?frame') -eq 1 })
Start-Sleep 1
Click-Screen
Check 'a click reaches the frame' (Wait-For 5 { (Get-Hits '/tell?click-in-frame') -eq 1 })
Start-Sleep 2
Save-Screen 'door-frame'
Check 'an upload button in a frame opens no window' ((Get-Dialogs) -eq $dialogs)
if ((Get-Dialogs) -ne $dialogs) { [Windows.Forms.SendKeys]::SendWait('{ESC}') }
Start-Sleep 5
Set-Clipboard 'alice'
$opens = Get-Hits '/tell?open'
Click-Screen
Check 'the page is still the same one' (Wait-For 5 { (Get-Hits '/tell?step') -eq 8 })
Check 'the reset opens the site although the page asks to stay' (Wait-For 60 { (Get-Hits '/tell?open') -gt $opens })
Save-Screen 'door-reset'
Check 'and without the visitor''s data' ((Get-Hits '/tell?open,name=,cookie=.') -eq (Get-Hits '/tell?open'))
Check 'and with an empty clipboard' (-not (Get-Clipboard))
Stop-Process -Id $launcher.Id -Force
Start-Sleep 3

# --- pages that hang ---
Set-Content "$site\hang.html" '<!doctype html><h1>hang</h1><script>fetch(`/tell?hang&${Math.random()}`); setTimeout(() => { for (;;); }, 5000)</script>'
Set-Content "$site\slow.html" '<!doctype html><h1>slow</h1><script async src="http://127.0.0.1:8098/never.js"></script><script>fetch(`/tell?slow&${Math.random()}`)</script>'
$awake = $ini -replace 'screensaver_seconds = 300', 'screensaver_seconds = 0'
$awake -replace 'home\.html', 'hang.html' | Set-Content "$folder\kiosk.ini"
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'a page that hangs opens' (Wait-For 60 { (Get-Hits '/tell?hang') -ge 1 })
Check 'and opens again without a touch' (Wait-For 60 { (Get-Hits '/tell?hang') -ge 2 })
Stop-Process -Id $launcher.Id -Force
Start-Sleep 3
$never = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 8098) # takes connections, never answers
$never.Start()
$awake -replace 'home\.html', "slow.html`nallowlist = http://127.0.0.1:8099/ http://127.0.0.1:8098/" | Set-Content "$folder\kiosk.ini"
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'a page that never finishes loading opens' (Wait-For 60 { (Get-Hits '/tell?slow') -ge 1 })
Check 'and waits for its script' $never.Pending()
Start-Sleep 105 # the self-check looks after 90 seconds
Check 'and stays' ((Get-Hits '/tell?slow') -eq 1)
Save-Screen 'slow'
Stop-Process -Id $launcher.Id -Force
$never.Stop()
Start-Sleep 3

$ini | Set-Content "$folder\kiosk.ini"
$loads = Get-PageLoads
$launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
Check 'with the usual settings the site opens' (Wait-For 60 { (Get-PageLoads) -gt $loads })
Start-Sleep 5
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
