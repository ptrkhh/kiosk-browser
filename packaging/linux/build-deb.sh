#!/usr/bin/env bash
set -euo pipefail
umask 022

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
STAGE="${KIOSK_DEB_STAGE:-$ROOT/packaging/linux/.stage}"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml")"
OUT="${1:-$ROOT/kiosk_${VERSION}_amd64.deb}"

test -x "$ROOT/target/release/kiosk-main"
test -x "$ROOT/target/release/kiosk-launcher"
rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN" "$STAGE/usr/lib/kiosk" "$STAGE/usr/share/kiosk" \
  "$STAGE/usr/lib/systemd/system"

install -m 0755 "$ROOT/target/release/kiosk-main" "$STAGE/usr/lib/kiosk/kiosk-main"
install -m 0755 "$ROOT/target/release/kiosk-launcher" "$STAGE/usr/lib/kiosk/kiosk-launcher"
install -m 0755 "$ROOT/target/release/examples/kioskctl" "$STAGE/usr/lib/kiosk/kioskctl"
strip --strip-unneeded "$STAGE"/usr/lib/kiosk/{kiosk-main,kiosk-launcher,kioskctl}
for page in offline.html pinpad.html safe.html splash.html; do
  install -m 0644 "$ROOT/crates/kiosk-main/bundled/$page" "$STAGE/usr/lib/kiosk/$page"
done
install -m 0644 "$ROOT/packaging/linux/kiosk.service" "$STAGE/usr/lib/systemd/system/kiosk.service"
install -m 0644 "$ROOT/dist-template/kiosk.ini" "$STAGE/usr/share/kiosk/kiosk.ini.example"
install -m 0644 "$ROOT/dist-template/kiosk-config.json" \
  "$STAGE/usr/share/kiosk/kiosk-config.json.example"
install -m 0644 "$ROOT"/dist-template/kiosk-{offline,screensaver}.mp4 "$STAGE/usr/share/kiosk/"
install -m 0755 "$ROOT/packaging/linux/kiosk-session" "$STAGE/usr/lib/kiosk/kiosk-session"
install -m 0755 "$ROOT/packaging/linux/kiosk-provision-credential" \
  "$STAGE/usr/lib/kiosk/kiosk-provision-credential"
install -m 0755 "$ROOT/packaging/linux/DEBIAN/postinst" "$STAGE/DEBIAN/postinst"
install -m 0755 "$ROOT/packaging/linux/DEBIAN/prerm" "$STAGE/DEBIAN/prerm"
install -m 0755 "$ROOT/packaging/linux/DEBIAN/postrm" "$STAGE/DEBIAN/postrm"
install -m 0644 "$ROOT/packaging/linux/DEBIAN/control.in" "$STAGE/DEBIAN/control"

# Keep the substvar flow explicit. dpkg-deb -b over a hand-written control
# would otherwise leave the literal ${shlibs:Depends} in the package. The
# helper expects a debian/control source stanza, so run it from a tiny throwaway
# build context rather than weakening the package metadata.
SHLIBDEPS_DIR="$(mktemp -d)"
trap 'rm -rf "$SHLIBDEPS_DIR"' EXIT
mkdir -p "$SHLIBDEPS_DIR/debian"
install -m 0644 "$STAGE/DEBIAN/control" "$SHLIBDEPS_DIR/debian/control"
(cd "$SHLIBDEPS_DIR" && dpkg-shlibdeps -O \
  -e "$STAGE/usr/lib/kiosk/kiosk-main" \
  -e "$STAGE/usr/lib/kiosk/kiosk-launcher" \
  -e "$STAGE/usr/lib/kiosk/kioskctl") > "$STAGE/DEBIAN/substvars"
cat > "$SHLIBDEPS_DIR/changelog" <<CHANGELOG
kiosk ($VERSION) stable; urgency=medium

  * See https://github.com/ptrkhh/kiosk-browser/releases

 -- ptrkhh <ptrkhh@users.noreply.github.com>  $(date -R)
CHANGELOG
install -d "$STAGE/usr/share/doc/kiosk"
gzip -9nc "$SHLIBDEPS_DIR/changelog" > "$STAGE/usr/share/doc/kiosk/changelog.gz"
(cd "$SHLIBDEPS_DIR" && dpkg-gencontrol -pkiosk -P"$STAGE" \
  -c"$STAGE/DEBIAN/control" -l"$SHLIBDEPS_DIR/changelog" \
  -T"$STAGE/DEBIAN/substvars" -O"$STAGE/DEBIAN/control.generated")
mv "$STAGE/DEBIAN/control.generated" "$STAGE/DEBIAN/control"
rm "$STAGE/DEBIAN/substvars"
if grep -q '${shlibs:Depends}' "$STAGE/DEBIAN/control"; then
  echo "refusing to package literal shlibs substvar" >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT")"
# Without this the installed files belong to whoever built the package.
dpkg-deb --root-owner-group -b "$STAGE" "$OUT"
echo "built $OUT"
