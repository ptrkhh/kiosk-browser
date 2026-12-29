#!/usr/bin/env bash
# build-rust.sh NDK OUTPUT: the shared Rust code for the processors of Android tablets, and for the
# x86_64 simulator. Called by Gradle.
set -euo pipefail
ndk=$1
output=$2
cd "$(dirname "$0")/.."
tools="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
[ -d "$tools" ] || tools="$ndk/toolchains/llvm/prebuilt/darwin-x86_64/bin"
api=29

while read -r abi target clang; do
  name=${target//-/_}
  export "CC_$name=$tools/$clang$api-clang" "AR_$name=$tools/llvm-ar"
  export "CARGO_TARGET_$(tr a-z A-Z <<<"$name")_LINKER=$tools/$clang$api-clang"
  cargo build --release -p kiosk-android --target "$target"
  mkdir -p "$output/$abi"
  cp "${CARGO_TARGET_DIR:-target}/$target/release/libkiosk_android.so" "$output/$abi/"
done <<'ABIS'
arm64-v8a aarch64-linux-android aarch64-linux-android
armeabi-v7a armv7-linux-androideabi armv7a-linux-androideabi
x86_64 x86_64-linux-android x86_64-linux-android
ABIS
