#!/usr/bin/env python3
"""Sets up a simulated tablet with the QR code that make-qr.html draws.

The page runs in Chrome, zbarimg reads the picture, and ScanQr.java hands the content to Android's
own set-up, as Google's set-up wizard does on a real tablet. Android then downloads the app from
here. Needs what test-tablet.py needs, and google-chrome, zbarimg and the Android SDK.
"""
import argparse
import base64
import http.server
import importlib
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time

sys.dont_write_bytecode = True
tablet_test = importlib.import_module("test-tablet")
APP, HERE, SITE, Tablet = tablet_test.APP, tablet_test.HERE, tablet_test.SITE, tablet_test.Tablet
adb, shell, connect, started = tablet_test.adb, tablet_test.shell, tablet_test.connect, tablet_test.started
expect, opens, wait = tablet_test.expect, tablet_test.opens, tablet_test.wait

FILES = 8097
INI = f"""; a comment
url = http://localhost:{SITE}/
device_id = "Zürich; <1> & 'zwei'"
  pin = 1234
# another one

exit_taps = 3
connectivity_check_url = http://localhost:{SITE}/check
"""
# What is left of it in the code.
SHORT = "\n".join(line.strip() for line in INI.splitlines() if line and line[0] not in ";#")


def use_page(fields, *options):
    """make-qr.html in Chrome, after somebody filled these fields in and pressed the button."""
    folder = pathlib.Path(tempfile.mkdtemp())
    (folder / "qrcode.js").write_text((HERE.parent / "setup/qrcode.js").read_text())
    (folder / "page.html").write_text((HERE.parent / "setup/make-qr.html").read_text() + f"""<script>
      for (const [id, value] of Object.entries({json.dumps(fields)})) document.getElementById(id).value = value;
      document.querySelector('form').requestSubmit();
    </script>""")
    return folder, subprocess.run(
        ["google-chrome", "--headless", "--no-sandbox", "--disable-gpu", "--window-size=1000,2400",
         *(option.format(folder) for option in options), f"file://{folder}/page.html"],
        check=True, capture_output=True, timeout=120).stdout.decode()


def scan(fields):
    """What the picture on the page says, read by another program than the one that drew it."""
    folder, _ = use_page(fields, "--screenshot={}/page.png")
    return subprocess.run(["zbarimg", "--quiet", "--raw", folder / "page.png"],
                          check=True, capture_output=True, timeout=60).stdout.decode()


def says(ini):
    """The page's message, and whether it drew a code."""
    _, page = use_page({"ini": ini}, "--dump-dom")
    return re.search(r'<p id="problem"[^>]*>(.*?)</p>', page, re.S)[1], "<svg" in page


def test_page():
    code = json.loads(scan({"ini": INI, "ssid": 'Café "5G"', "password": "pa'ss\\wörd"}))
    get = lambda name: code["android.app.extra.PROVISIONING_" + name]
    expect("the code has the settings without the comments", get("ADMIN_EXTRAS_BUNDLE") == {"kiosk.ini": SHORT})
    expect("and the Wi-Fi", (get("WIFI_SSID"), get("WIFI_SECURITY_TYPE"), get("WIFI_PASSWORD"))
           == ('Café "5G"', "WPA", "pa'ss\\wörd"))
    expect("settings with a PIN are fine", says("url = https://example.com/\nPIN = \"4291\"") == ("", True))
    for ini in ("url = https://example.com/", "url = https://example.com/\n;pin = 4291", "url = https://example.com/\npin ="):
        message, drawn = says(ini)
        expect("without a PIN it warns", drawn and "only a factory reset" in message)
    for ini in ("pin = 4291", "url = example.com\npin = 4291", ";url = https://example.com/\npin = 4291"):
        message, drawn = says(ini)
        expect("without a web address there is no code", not drawn and "https://" in message)


def checksum(apk):
    """Of the certificate, the way the page wants it."""
    tools = sorted((pathlib.Path(os.environ["ANDROID_HOME"]) / "build-tools").iterdir())[-1]
    text = subprocess.run([tools / "apksigner", "verify", "--print-certs", apk],
                          check=True, capture_output=True, text=True).stdout
    digest = re.search(r"certificate SHA-256 digest: (\w+)", text)[1]
    return base64.urlsafe_b64encode(bytes.fromhex(digest)).decode().rstrip("=")


def build_scanner(folder):
    sdk = pathlib.Path(os.environ["ANDROID_HOME"])
    tools = sorted((sdk / "build-tools").iterdir())[-1]
    android = sorted((sdk / "platforms").glob("android-3?/android.jar"))[-1]
    subprocess.run(["javac", "-cp", android, "-d", folder, HERE / "ScanQr.java"], check=True)
    subprocess.run([tools / "d8", "--min-api", "29", "--lib", android, "--output", folder / "scanner.jar",
                    *folder.glob("ScanQr*.class")], check=True)
    return folder / "scanner.jar"


def next_screen(tablet, seen):
    """Agrees to whatever Android asks, and keeps a picture of every screen."""
    shell("rm -f /sdcard/view.xml; uiautomator dump /sdcard/view.xml", check=False)
    view = shell("cat /sdcard/view.xml", check=False)
    texts = re.findall(r'text="([^"]+)"', view)
    if texts and texts not in seen:
        seen.append(texts)
        tablet.pixel(0.5, 0.5, f"qr-{len(seen)}")
        print("  Android:", *texts, sep=" | ", flush=True)
    button = re.search(r'text="(?:Next|Accept &amp; continue)"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', view)
    if button:
        left, top, right, bottom = map(int, button.groups())
        shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")


def test_tablet(args):
    fields = {"ini": INI, "ssid": "AndroidWifi", "security": "NONE",  # the simulated Wi-Fi
              "url": f"http://10.0.2.2:{FILES}/kiosk-android.apk", "checksum": checksum(args.apk)}
    folder = pathlib.Path(tempfile.mkdtemp())
    (folder / "code.json").write_text(scan(fields))
    scanner = build_scanner(folder)

    class Download(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", str(args.apk.stat().st_size))
            self.end_headers()
            self.wfile.write(args.apk.read_bytes())

    for port, handler in ((SITE, tablet_test.Site), (tablet_test.OTHER, tablet_test.Site), (FILES, Download)):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", port), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
    started()
    wait("adb runs as root", lambda: "root" in adb("root", check=False), 60)
    adb("wait-for-device")
    connect()
    shell("am task lock stop")  # Android does not remove an app that is pinned
    adb("uninstall", APP, check=False)
    expect("the tablet has no kiosk", APP not in shell("pm list packages"))
    # The guide says to touch the hint about the full screen away. It would cover the site.
    shell("settings put secure immersive_mode_confirmations confirmed")
    tablet = Tablet(args.screens, True)
    try:
        # As before Android's first set-up.
        shell("settings put secure user_setup_complete 0; settings put global device_provisioned 0")
        adb("push", str(folder / "code.json"), str(scanner), "/data/local/tmp/")
        expect("Android takes the content of the code", "scanned" in shell(
            "CLASSPATH=/data/local/tmp/scanner.jar app_process /system/bin ScanQr /data/local/tmp/code.json 2>&1"))
        seen = []

        def is_owner():
            next_screen(tablet, seen)
            return "lock=full" in tablet.state()
        wait("Android downloads the app and makes it the owner of the tablet", is_owner, 240)
        if int(shell("getprop ro.build.version.sdk")) >= 31:
            # Google's wizard asks for this at its end. Before Android 12 it was not needed.
            shell("am start -a android.app.action.PROVISION_FINALIZATION_INSIDE_SUW")
        wait("the app gets the settings", lambda: "kiosk.ini" in shell(
            f"ls /data/data/{APP}/files/settings", check=False), 60)
        expect("they are the ones from the page", shell(f"content read --uri {tablet_test.DOOR}/kiosk.ini") == SHORT)
        opens(tablet, "after Android's set-up", lambda: shell(
            "settings put secure user_setup_complete 1; settings put global device_provisioned 1; input keyevent HOME"), "qr-site")
        wait("the tablet is locked", lambda: "locked=true" in tablet.state(), 60)
        shell("input keyevent HOME")
        time.sleep(3)
        expect("HOME does nothing", APP in tablet.front() and tablet.shows_site("qr-home"))
    except BaseException:
        tablet.pixel(0.5, 0.5, "qr-failed")
        log = shell("logcat -d", check=False)
        (args.screens / "qr-logcat.txt").write_text(log)
        print(tablet.front(), tablet.state(), *re.findall(r".* ManagedProvisioning: .*", log)[-40:], sep="\n")
        raise


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--apk", type=pathlib.Path, required=True)
    parser.add_argument("--screens", type=pathlib.Path, required=True)
    args = parser.parse_args()
    args.screens.mkdir(parents=True, exist_ok=True)
    test_page()
    test_tablet(args)
    print("PASSED")


if __name__ == "__main__":
    main()
