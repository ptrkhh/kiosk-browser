<#
Sets a tablet up over USB: installs the kiosk, locks the tablet and copies the settings.
Run it again after every change:

  powershell -ExecutionPolicy Bypass -File setup-usb.ps1 kiosk-android.apk FOLDER

FOLDER has kiosk.ini and, if you use them, kiosk-config.json, kiosk-credential.json (the Google
key), kiosk-offline.mp4 and kiosk-screensaver.mp4. Needs adb and a tablet with USB debugging on.
#>
param([Parameter(Mandatory)][string]$Apk, [Parameter(Mandatory)][string]$Folder)
if (-not (Test-Path -LiteralPath $Apk) -or -not (Test-Path -LiteralPath "$Folder\kiosk.ini")) {
    throw 'Usage: setup-usb.ps1 kiosk-android.apk FOLDER   (a folder with kiosk.ini)'
}
$app = 'io.github.ptrkhh.kiosk'
$door = "content://$app.setup"
$temporary = '/data/local/tmp/kiosk-setup'
function Invoke-Adb { adb @args; if ($LASTEXITCODE) { throw "adb $args failed" } }
function Test-Owner { [bool](adb shell content call --uri $door --method state | Select-String -SimpleMatch "lock=full") }

Invoke-Adb wait-for-device
Invoke-Adb install -r $Apk
# Only a tablet without any account can be locked completely.
if (-not (Test-Owner)) { $answer = adb shell "dpm set-device-owner $app/.AdminReceiver 2>&1" }

Invoke-Adb shell "rm -rf $temporary && mkdir -m 700 $temporary"
try {
    foreach ($name in 'kiosk.ini', 'kiosk-config.json', 'kiosk-credential.json', 'kiosk-offline.mp4', 'kiosk-screensaver.mp4') {
        if (Test-Path -LiteralPath "$Folder\$name") {
            Invoke-Adb push "$Folder\$name" "$temporary/$name"
            Invoke-Adb shell "content write --uri $door/$name < $temporary/$name"
        } else {
            Invoke-Adb shell "content delete --uri $door/$name"
        }
    }
} finally {
    adb shell "rm -rf $temporary"
}

$full = Test-Owner
if (-not $full) {
    Invoke-Adb shell "cmd package set-home-activity $app/.MainActivity >/dev/null"
    # The kiosk still gives the site only what content.permissions allows.
    foreach ($permission in 'CAMERA', 'RECORD_AUDIO', 'ACCESS_COARSE_LOCATION', 'ACCESS_FINE_LOCATION', 'ACCESS_LOCAL_NETWORK') {
        adb shell "pm grant $app android.permission.$permission >/dev/null 2>&1"
    }
}
# Android's hint "Viewing full screen" would cover the site until somebody touches it.
Invoke-Adb shell 'settings put secure immersive_mode_confirmations confirmed'
# It reads the settings when it starts.
Invoke-Adb shell "content call --uri $door --method stop >/dev/null"
Start-Sleep 2
Invoke-Adb shell "am start -n $app/.OpenActivity >/dev/null"
if ($full) {
    Write-Host 'Done. The tablet is locked.'
} else {
    Write-Host 'Done, but with the WEAK lock: people can leave the kiosk. Tap "Got it" on the tablet.'
    Write-Host "Android's reason: $($answer | Where-Object { $_ -and $_ -notmatch 'occurred while' } | Select-Object -First 1)"
    Write-Host 'For the full lock, reset the tablet, skip adding an account, and run this again.'
}
