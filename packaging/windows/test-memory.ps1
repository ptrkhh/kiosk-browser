# Long test of the memory limit and the nightly reload, with a page that keeps using more memory.
# Only for a disposable Windows machine: it deletes the kiosk's logs in ProgramData.
param([Parameter(Mandatory)][string]$Zip)
$ErrorActionPreference = 'Stop'
$folder = "$env:TEMP\kiosk-memory\kiosk"
$data = "$env:ProgramData\kiosk"
$failed = $false

function Check([string]$Name, [bool]$Ok) {
    if ($Ok) { Write-Host "ok    $Name" } else { Write-Host "FAIL  $Name"; $script:failed = $true }
}
function Wait-For([int]$Seconds, [scriptblock]$Test) {
    foreach ($i in 1..$Seconds) { if (& $Test) { return $true }; Start-Sleep 1 }
    return $false
}
function Get-Events([string]$Name) {
    Get-ChildItem "$data\spool*" -Recurse -Filter *.jsonl -ErrorAction SilentlyContinue |
        Get-Content | ForEach-Object { ($_ | ConvertFrom-Json).jsonPayload } | Where-Object event -EQ $Name
}
function Get-Memory { @(Get-Events 'health.sample' | ForEach-Object webview_rss_mb) }
function Get-PageLoads { @(Select-String -Path $serverLog -SimpleMatch "GET /opened?$page" -ErrorAction SilentlyContinue).Count }
function Start-Kiosk([string]$Page, [hashtable]$Maintenance) {
    Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
    $script:page = $Page
    $settings = @{ url = "http://127.0.0.1:8099/$Page"; idle_reset_seconds = 0 } + $Maintenance
    $settings.GetEnumerator() | ForEach-Object { "$($_.Key) = $($_.Value)" } | Set-Content "$folder\kiosk.ini"
    $script:loads = Get-PageLoads
    $script:launcher = Start-Process "$folder\kiosk-launcher.exe" -PassThru
    Check "$Page opens" (Wait-For 60 { (Get-PageLoads) -gt $script:loads })
}
function Stop-Kiosk {
    Stop-Process -Id $launcher.Id -Force
    Start-Sleep 5
}

Expand-Archive -LiteralPath $Zip -DestinationPath "$env:TEMP\kiosk-memory"
$site = New-Item -ItemType Directory "$env:TEMP\kiosk-memory\site"
# The page itself can come from the browser's cache, so it tells the server that it is open.
$opened = '<script>fetch("/opened?" + location.pathname.slice(1) + "&" + Math.random())</script>'
Set-Content "$site\plain.html" "<!doctype html><title>plain</title><h1>plain page</h1>$opened"
# The kiosk measures once a minute, and restarts after five times too much.
# 10 MB every second, up to 700 MB.
Set-Content "$site\leak.html" ('<!doctype html>' + $opened + @'
<title>leak</title><h1>leaking page</h1>
<script>const kept = []; setInterval(() => { if (kept.length < 70) kept.push(new Uint8Array(1e7).fill(kept.length + 1)); }, 1000);</script>
'@)
$serverLog = "$env:TEMP\kiosk-memory\site.log"
$server = Start-Process python -PassThru -WindowStyle Hidden -RedirectStandardError $serverLog `
    -ArgumentList "-u -m http.server 8099 --bind 127.0.0.1 --directory `"$site`""

Start-Kiosk plain.html @{ max_webview_mem_mb = 1500 }
Start-Sleep 90
$plain = (Get-Memory)[-1]
Write-Host "A plain page uses $plain MB."
Check 'a plain page stays below half of the default limit' ($plain -gt 0 -and $plain -lt 750)
Stop-Kiosk

$limit = $plain + 300
Start-Kiosk leak.html @{ max_webview_mem_mb = $limit }
Check "above $limit MB the kiosk restarts" (Wait-For 480 { Get-Events 'watchdog.restart' })
Check 'because of the limit' (@(Get-Events 'watchdog.restart')[0].code -eq 80)
Check 'and opens the page again' (Wait-For 60 { (Get-PageLoads) -ge $loads + 2 })
Check 'without the safe page' (-not (Get-Events 'watchdog.safe_mode'))
Stop-Kiosk

$night = (Get-Date).AddMinutes(4)
$night = $night.AddSeconds(-$night.Second)
# Or the new page would have filled the memory again before the next measurement.
$until = ([DateTimeOffset]$night).ToUnixTimeMilliseconds()
(Get-Content "$site\leak.html" -Raw).Replace('kept.length < 70', "kept.length < 70 && Date.now() < $until") |
    Set-Content "$site\night.html"
Start-Kiosk night.html @{ max_webview_mem_mb = 0; nightly_reload = $night.ToString('HH:mm') }
Check 'the nightly reload opens the page again' (Wait-For 300 { (Get-PageLoads) -ge $loads + 2 })
$peak = (Get-Memory | Measure-Object -Maximum).Maximum
Start-Sleep 70
$after = (Get-Memory)[-1]
Write-Host "$peak MB before the reload, $after MB after it."
Check 'the memory is free again' ($after -lt $peak - 200)
Check 'without a restart of the app' (-not (Get-Events 'watchdog.restart'))
Stop-Kiosk
Stop-Process -Id $server.Id -Force
if ($failed) { exit 1 }
