#!/usr/bin/env bash
# Sets a tablet up over USB: installs the kiosk, locks the tablet and copies the settings.
# Run it again after every change.
#
#   setup-usb.sh kiosk-android.apk FOLDER
#
# FOLDER has kiosk.ini and, if you use them, kiosk-credential.json (the Google key), kiosk-offline.mp4
# and kiosk-screensaver.mp4. Needs adb (README.md says how) and a tablet with USB debugging on.
set -euo pipefail
if [ $# != 2 ] || [ ! -f "$1" ] || [ ! -f "$2/kiosk.ini" ]; then
  echo "Usage: setup-usb.sh kiosk-android.apk FOLDER   (a folder with kiosk.ini)" >&2
  exit 2
fi
if [ -e "$2/kiosk-config.json" ]; then
  echo "kiosk-config.json is not used any more. Move its settings to kiosk.ini and delete it." >&2
  exit 2
fi
PATH="$PATH:$(cd "$(dirname "$0")" && pwd)/platform-tools"
if ! command -v adb >/dev/null; then
  echo "adb is missing. Get it from https://developer.android.com/tools/releases/platform-tools" >&2
  echo "and unpack it next to this script, so that there is a folder platform-tools." >&2
  exit 2
fi
app=io.github.ptrkhh.kiosk
door=content://$app.setup
temporary=/data/local/tmp/kiosk-setup

# Android's `content` tool ends with 0 even when it failed, such as while the app starts again after
# an update. The tablet would keep its old settings and nobody would know.
tell() {
  local answer
  for _ in 1 2 3 4 5; do
    if answer=$(adb shell "content $1 2>&1") && ! grep -qi error <<<"$answer"; then
      echo "$answer"
      return
    fi
    sleep 2
  done
  echo "The tablet did not take it: $answer" >&2
  return 1
}
is_owner() { tell "call --uri $door --method state" | grep -q lock=full; }

adb wait-for-device
adb install -r "$1"
# Only a tablet without any account can be locked completely.
if ! is_owner; then
  answer=$(adb shell dpm set-device-owner "$app/.AdminReceiver" 2>&1 || true)
fi

adb shell "rm -rf $temporary && mkdir -m 700 $temporary"
trap 'adb shell rm -rf $temporary' EXIT
for name in kiosk.ini kiosk-credential.json kiosk-offline.mp4 kiosk-screensaver.mp4; do
  if [ -f "$2/$name" ]; then
    adb push "$2/$name" "$temporary/$name"
    tell "write --uri $door/$name < $temporary/$name" >/dev/null
  else
    tell "delete --uri $door/$name" >/dev/null
  fi
done

if is_owner; then
  lock=full
else
  lock=weak
  tell "call --uri $door --method home" >/dev/null
  adb shell cmd package set-home-activity "$app/.Home" >/dev/null
  # The kiosk still gives the site only what kiosk.ini allows.
  for permission in CAMERA RECORD_AUDIO ACCESS_COARSE_LOCATION ACCESS_FINE_LOCATION ACCESS_LOCAL_NETWORK; do
    adb shell pm grant "$app" "android.permission.$permission" >/dev/null 2>&1 || true
  done
fi
# Android's hint "Viewing full screen" would cover the site until somebody touches it.
adb shell settings put secure immersive_mode_confirmations confirmed
# It reads the settings when it starts.
tell "call --uri $door --method stop" >/dev/null
sleep 2
adb shell am start -n "$app/.OpenActivity" >/dev/null
if [ $lock = full ]; then
  echo "Done. The tablet is locked."
  if ! grep -qiE '^[[:space:]]*pin[[:space:]]*=[[:space:]]*"?[0-9]' "$2/kiosk.ini"; then
    echo "kiosk.ini has no PIN. Add one and run this again: without a PIN only a factory reset opens this tablet."
  fi
else
  echo "Done, but with the WEAK lock: people can leave the kiosk. Tap \"Got it\" on the tablet."
  echo "Android's reason: $(grep -v 'occurred while' <<<"${answer:-}" | grep -m1 . || true)"
  echo "For the full lock, reset the tablet, skip adding an account, and run this again."
fi
