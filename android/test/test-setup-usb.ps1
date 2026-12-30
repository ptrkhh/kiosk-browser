<#
Runs setup-usb.ps1 the way the guide says, with the PowerShell that comes with Windows (5.1) and a
pretend adb.exe that writes down what reaches it. The tablet tests run the script with a real adb.
#>
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -ne 5) { throw 'This is a test for Windows PowerShell 5.1.' }

# A space, an apostrophe and a letter that is not in ASCII, as in many people's folders.
$work = Join-Path $env:TEMP ("kiosk of J" + [char]0xF6 + "rg's " + [guid]::NewGuid().ToString('N').Substring(0, 6))
$settings = "$work\my settings"
$null = New-Item -ItemType Directory "$work\adb", $settings
Set-Content "$work\kiosk-android.apk", "$settings\kiosk.ini", "$settings\kiosk-offline.mp4" 'x'
Add-Type -OutputAssembly "$work\adb\adb.exe" -OutputType ConsoleApplication -TypeDefinition @'
using System;
using System.IO;
static class Adb {
    static int Main(string[] arguments) {
        string log = Environment.GetEnvironmentVariable("FAKE_LOG"), fault = Environment.GetEnvironmentVariable("FAKE_FAULT");
        string line = string.Join("|", arguments);
        string before = File.Exists(log) ? File.ReadAllText(log) : "";
        File.AppendAllText(log, line + "\n");
        if (before == "") Console.Error.WriteLine("* daemon not running; starting now at tcp:5037");
        if (line.StartsWith("install") && fault == "install") {
            Console.Error.WriteLine("adb: failed to install");
            return 1;
        }
        // Android's `content` tool ends with 0 even then.
        if (line.Contains("content write") && (fault == "write" || fault == "once" && !before.Contains("content write"))) {
            Console.WriteLine("Error while accessing provider:io.github.ptrkhh.kiosk.setup");
        }
        if (line.Contains("dpm set-device-owner")) {
            if (fault == "account") {
                Console.WriteLine("\njava.lang.IllegalStateException: Not allowed to set the device owner because there are already some accounts on the device.");
                return 255;
            }
            Console.WriteLine("Success: Device owner set to package io.github.ptrkhh.kiosk/.AdminReceiver");
        }
        if (line.Contains("--method state")) {
            bool full = fault != "account" && before.Contains("dpm set-device-owner");
            Console.WriteLine("Result: Bundle[{lock=" + (full ? "full" : "weak") + ", locked=false}]");
        }
        return 0;
    }
}
'@

$normal = $env:PATH
$failed = 0
function Test-That([string]$What, [bool]$Ok) {
    if ($Ok) { Write-Host "ok: $What" } else { Write-Host "FAILED: $What"; $script:failed++ }
}
function Invoke-SetUp([string]$Fault, [string]$Path = "$work\adb;$normal") {
    $env:FAKE_FAULT = $Fault
    $env:FAKE_LOG = "$work\$Fault.log"
    $env:PATH = $Path
    $script = (Resolve-Path "$PSScriptRoot\..\setup\setup-usb.ps1").Path
    $ErrorActionPreference = 'Continue' # what adb writes to stderr is no error here
    $said = (powershell -NoProfile -ExecutionPolicy Bypass -File $script "$work\kiosk-android.apk" $settings 2>&1) -join "`n"
    $code = $LASTEXITCODE
    $env:PATH = $normal
    Write-Host "--- $Fault (exit code $code)`n$said"
    @{ Said = $said; Code = $code; Adb = @(if (Test-Path -LiteralPath $env:FAKE_LOG) { Get-Content -LiteralPath $env:FAKE_LOG -Encoding UTF8 }) }
}

$door = 'content://io.github.ptrkhh.kiosk.setup'
$temporary = '/data/local/tmp/kiosk-setup'
$run = Invoke-SetUp 'none'
$run.Adb | Write-Host
$expected = @(
    'wait-for-device'
    "install|-r|$work\kiosk-android.apk"
    "shell|content call --uri $door --method state 2>&1"
    'shell|dpm set-device-owner io.github.ptrkhh.kiosk/.AdminReceiver 2>&1'
    "shell|rm -rf $temporary && mkdir -m 700 $temporary"
    "push|$settings/kiosk.ini|$temporary/kiosk.ini"
    "shell|content write --uri $door/kiosk.ini < $temporary/kiosk.ini 2>&1"
    "shell|content delete --uri $door/kiosk-credential.json 2>&1"
    "push|$settings/kiosk-offline.mp4|$temporary/kiosk-offline.mp4"
    "shell|content write --uri $door/kiosk-offline.mp4 < $temporary/kiosk-offline.mp4 2>&1"
    "shell|content delete --uri $door/kiosk-screensaver.mp4 2>&1"
    "shell|rm -rf $temporary"
    "shell|content call --uri $door --method state 2>&1"
    'shell|settings put secure immersive_mode_confirmations confirmed'
    "shell|content call --uri $door --method stop 2>&1"
    'shell|am start -n io.github.ptrkhh.kiosk/.OpenActivity >/dev/null'
)
Test-That 'every command reaches adb in one piece' (($run.Adb -join "`n") -ceq ($expected -join "`n"))
Test-That 'it says that the tablet is locked' ($run.Code -eq 0 -and $run.Said -match 'Done\. The tablet is locked\.')

$run = Invoke-SetUp 'account'
Test-That 'with an account it says that the lock is weak, and why' (
    $run.Code -eq 0 -and $run.Said -match 'WEAK lock' -and $run.Said -match "Android's reason: .*already some accounts")
Test-That 'and the kiosk becomes the home screen' (
    $run.Adb -contains 'shell|cmd package set-home-activity io.github.ptrkhh.kiosk/.Home >/dev/null')

$run = Invoke-SetUp 'once'
Test-That 'it tries again when the tablet did not take a file' (
    $run.Code -eq 0 -and @($run.Adb -like '*content write*/kiosk.ini <*').Count -eq 2)

foreach ($fault in 'write', 'install') {
    $run = Invoke-SetUp $fault
    Test-That "it ends with an error when this fails: $fault" ($run.Code -ne 0 -and $run.Said -notmatch 'Done')
}
Test-That 'and leaves no settings behind' ((Get-Content "$work\write.log" -Tail 1) -eq "shell|rm -rf $temporary")

$run = Invoke-SetUp 'missing' "$env:SystemRoot\System32;$env:SystemRoot\System32\WindowsPowerShell\v1.0"
Test-That 'without adb it says so, once, and not that it is done' (
    $run.Code -ne 0 -and $run.Said -notmatch 'Done' -and $run.Said -match 'adb is missing')

Remove-Item -Recurse -LiteralPath $work
if ($failed) { throw "$failed checks failed" }
Write-Host 'PASSED'
exit 0 # not the exit code of the last try
