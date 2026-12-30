<#
Sets a tablet up over USB: installs the kiosk, locks the tablet and copies the settings.
Run it again after every change:

  powershell -ExecutionPolicy Bypass -File setup-usb.ps1 kiosk-android.apk FOLDER

FOLDER has kiosk.ini and, if you use them, kiosk-credential.json (the Google key), kiosk-offline.mp4
and kiosk-screensaver.mp4. Needs adb (README.md says how) and a tablet with USB debugging on.
#>
param([Parameter(Mandatory)][string]$Apk, [Parameter(Mandatory)][string]$Folder)
if (-not (Test-Path -LiteralPath $Apk) -or -not (Test-Path -LiteralPath "$Folder/kiosk.ini")) {
    throw 'Usage: setup-usb.ps1 kiosk-android.apk FOLDER   (a folder with kiosk.ini)'
}
if (Test-Path -LiteralPath "$Folder/kiosk-config.json") {
    throw 'kiosk-config.json is not used any more. Move its settings to kiosk.ini and delete it.'
}
$env:PATH += "$([IO.Path]::PathSeparator)$PSScriptRoot/platform-tools"
# Without this every command would fail and the last line would still say "Done".
if (-not (Get-Command adb -ErrorAction SilentlyContinue)) {
    throw 'adb is missing. Get it from https://developer.android.com/tools/releases/platform-tools and unpack it next to this script, so that there is a folder platform-tools.'
}
$app = 'io.github.ptrkhh.kiosk'
$door = "content://$app.setup"
$temporary = '/data/local/tmp/kiosk-setup'
function Invoke-Adb { adb @args; if ($LASTEXITCODE) { throw "adb $args failed" } }
# Android's `content` tool ends with 0 even when it failed, such as while the app starts again after
# an update. The tablet would keep its old settings and nobody would know.
function Invoke-Content([string]$Command) {
    foreach ($try in 1..5) {
        $answer = (adb shell "content $Command 2>&1") -join "`n"
        if (-not $LASTEXITCODE -and $answer -notmatch 'error') { return $answer }
        Start-Sleep 2
    }
    throw "The tablet did not take it: $answer"
}
function Test-Owner { (Invoke-Content "call --uri $door --method state") -match 'lock=full' }

Invoke-Adb wait-for-device
Invoke-Adb install -r $Apk
# Only a tablet without any account can be locked completely.
if (-not (Test-Owner)) { $answer = adb shell "dpm set-device-owner $app/.AdminReceiver 2>&1" }

Invoke-Adb shell "rm -rf $temporary && mkdir -m 700 $temporary"
try {
    foreach ($name in 'kiosk.ini', 'kiosk-credential.json', 'kiosk-offline.mp4', 'kiosk-screensaver.mp4') {
        if (Test-Path -LiteralPath "$Folder/$name") {
            Invoke-Adb push "$Folder/$name" "$temporary/$name"
            $null = Invoke-Content "write --uri $door/$name < $temporary/$name"
        } else {
            $null = Invoke-Content "delete --uri $door/$name"
        }
    }
} finally {
    adb shell "rm -rf $temporary"
}

$full = Test-Owner
if (-not $full) {
    $null = Invoke-Content "call --uri $door --method home"
    Invoke-Adb shell "cmd package set-home-activity $app/.Home >/dev/null"
    # The kiosk still gives the site only what kiosk.ini allows.
    foreach ($permission in 'CAMERA', 'RECORD_AUDIO', 'ACCESS_COARSE_LOCATION', 'ACCESS_FINE_LOCATION', 'ACCESS_LOCAL_NETWORK') {
        adb shell "pm grant $app android.permission.$permission >/dev/null 2>&1"
    }
}
# Android's hint "Viewing full screen" would cover the site until somebody touches it.
Invoke-Adb shell 'settings put secure immersive_mode_confirmations confirmed'
# It reads the settings when it starts.
$null = Invoke-Content "call --uri $door --method stop"
Start-Sleep 2
Invoke-Adb shell "am start -n $app/.OpenActivity >/dev/null"
if ($full) {
    Write-Host 'Done. The tablet is locked.'
    if (-not (Select-String -LiteralPath "$Folder/kiosk.ini" -Pattern '^\s*pin\s*=\s*"?\d' -Quiet)) {
        Write-Host 'kiosk.ini has no PIN. Add one and run this again: without a PIN only a factory reset opens this tablet.'
    }
} else {
    Write-Host 'Done, but with the WEAK lock: people can leave the kiosk. Tap "Got it" on the tablet.'
    Write-Host "Android's reason: $($answer | Where-Object { $_ -and $_ -notmatch 'occurred while' } | Select-Object -First 1)"
    Write-Host 'For the full lock, reset the tablet, skip adding an account, and run this again.'
}
