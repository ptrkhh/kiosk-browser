#!/usr/bin/env bash
# What setup-usb.sh says, with a pretend adb. The tablet tests run it with a real one.
set -euo pipefail
script=$(cd "$(dirname "$0")/../setup" && pwd)/setup-usb.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/my settings"
touch "$work/app.apk"
echo "url = https://example.com/" > "$work/my settings/kiosk.ini"
run() { bash "$script" "$work/app.apk" "$work/my settings" 2>&1; }

if command -v adb >/dev/null; then
  echo "skipped: this computer has adb"
else
  if said=$(run); then echo "FAILED: it works without adb: $said"; exit 1; fi
  grep -q 'adb is missing' <<<"$said"
fi

cat > "$work/bin/adb" <<'FAKE'
#!/bin/sh
case "$*" in *"--method state"*) echo "Result: Bundle[{lock=full, locked=false}]" ;; esac
FAKE
chmod +x "$work/bin/adb"
export PATH="$work/bin:$PATH"
said=$(run)
grep -q 'The tablet is locked' <<<"$said"
grep -q 'only a factory reset' <<<"$said"
echo 'pin = "4291"' >> "$work/my settings/kiosk.ini"
said=$(run)
grep -q 'The tablet is locked' <<<"$said"
if grep -q 'factory reset' <<<"$said"; then echo "FAILED: a warning although there is a PIN"; exit 1; fi
echo PASSED
