#!/usr/bin/env bash
# On GitHub's Ubuntu machine: starts a new simulated tablet. start-emulator.sh API, such as 35
set -euo pipefail
api=$1
image="system-images;android-$api;default;x86_64"
tools="$ANDROID_HOME/cmdline-tools/latest/bin"
export ANDROID_AVD_HOME="$PWD/avd"
mkdir -p "$ANDROID_AVD_HOME"
sudo chmod 666 /dev/kvm
# A download is sometimes broken.
for try in 1 2 3; do
  if (yes || true) | "$tools/sdkmanager" --install emulator platform-tools "$image" >/dev/null; then break; fi
  [ "$try" -lt 3 ]
  sleep 20
done
echo no | "$tools/avdmanager" create avd --force --name tablet --package "$image" --device "Nexus 10"
echo "hw.keyboard=no" >> "$ANDROID_AVD_HOME/tablet.avd/config.ini"
nohup "$ANDROID_HOME/emulator/emulator" -avd tablet -no-window -no-audio -no-boot-anim -no-snapshot \
  -gpu swiftshader_indirect -memory 4096 > emulator.log 2>&1 &
timeout 120 "$ANDROID_HOME/platform-tools/adb" wait-for-device
