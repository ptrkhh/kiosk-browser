#!/usr/bin/env python3
"""Sets up a simulated tablet with setup-usb.sh or .ps1 and uses it the way visitors and staff do.

Needs adb, pwsh and one started, empty emulator without a Google account and with `adb root`.
"""
import argparse
import http.server
import pathlib
import re
import subprocess
import tempfile
import threading
import time
import urllib.parse
import zlib

HERE = pathlib.Path(__file__).resolve().parent
APP = "io.github.ptrkhh.kiosk"
DOOR = f"content://{APP}.setup"
SITE, OTHER = 8099, 8098

# Green, so that a screenshot shows whether it is there. The bottom has no colour of its own. It tells the server what the last visitor
# left behind, and then leaves everything a page can leave behind.
PAGE = """<!doctype html><meta name="viewport" content="width=device-width">
<style>body{margin:0;background:linear-gradient(#00a000 85%,transparent 0);height:100vh} a,input{position:absolute;left:30%;width:40%;font-size:24px}</style>
<input id="field" style="top:20%">
<a id="link" style="top:50%" href="http://localhost:OTHER/link">other site</a>
<a style="top:60%" href="/file.zip" download>file</a>
<input type="file" style="top:70%">
<script>
const tell = (path) => fetch(path);
const db = () => new Promise((ok) => { const r = indexedDB.open('d'); r.onupgradeneeded = () => r.result.createObjectStore('s');
  r.onsuccess = () => ok(r.result); });
(async () => {
  const d = await db();
  const kept = await new Promise((ok) => { const r = d.transaction('s').objectStore('s').get('k'); r.onsuccess = () => ok(r.result); });
  const found = [document.cookie && 'cookie', localStorage.k && 'local', kept && 'database',
    window.caches && (await caches.keys()).length && 'cache',
    navigator.serviceWorker && (await navigator.serviceWorker.getRegistrations()).length && 'worker'];
  if (matchMedia('(prefers-color-scheme: dark)').matches) await tell('/dark');
  await tell('/found?' + found.filter(Boolean).join(','));
  document.cookie = 'k=1;max-age=99999'; localStorage.k = 1;
  d.transaction('s', 'readwrite').objectStore('s').put(1, 'k');
  // Killed while it wrote, the old web view of Android 10 cannot write this entry again.
  if (window.caches) await (await caches.open('c')).put('/x', new Response('x')).catch(() => {});
  if (navigator.serviceWorker) await navigator.serviceWorker.register('/worker.js').catch(() => tell('/no-worker'));
  await tell('/cached.js');
  await tell('/stored');
  fetch('http://localhost:OTHER/fetch', { mode: 'no-cors' });
  new Image().src = 'http://localhost:OTHER/image';
  alert('box'); print(); tell('/no-box');
})();
document.getElementById('field').addEventListener('input', (e) => tell('/typed?' + e.target.value));
if (location.search === '?hang') setTimeout(() => { for (;;); }, 500);
</script>""".replace("OTHER", str(OTHER))

hits, other_hits = [], []


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        other = self.server.server_port == OTHER
        (other_hits if other else hits).append(self.path)
        kind = "text/javascript" if self.path.endswith(".js") else "text/html"
        body = b"" if kind != "text/html" else PAGE.encode() if self.path.partition("?")[0] == "/" else b"ok"
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "max-age=99999" if self.path == "/cached.js" else "no-store")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def adb(*command, check=True):
    done = subprocess.run(["adb", *command], capture_output=True, timeout=180)
    if check and done.returncode:
        raise RuntimeError(f"adb {command}: {done.stdout.decode()}{done.stderr.decode()}")
    return done.stdout.decode(errors="replace").replace("\r", "")


def shell(command, check=True):
    return adb("shell", command, check=check).strip()


def wait(what, test, seconds):
    end = time.time() + seconds
    while time.time() < end:
        result = test()
        if result:
            print(f"ok: {what}", flush=True)
            return result
        time.sleep(1)
    raise SystemExit(f"FAILED: {what} (waited {seconds} s; the site got {hits[-12:]})")


def expect(what, ok):
    if not ok:
        raise SystemExit(f"FAILED: {what}")
    print(f"ok: {what}", flush=True)


class Tablet:
    def __init__(self, screens, full):
        self.screens, self.full = screens, full
        self.width, self.height = map(int, re.findall(r"(\d+)x(\d+)", shell("wm size"))[-1])

    def pixel(self, x, y, name="last"):
        """The colour at x, y (from 0 to 1) of a new screenshot, which is also saved."""
        png = subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True, timeout=60).stdout
        (self.screens / f"{name}.png").write_bytes(png)
        width, height, _, kind = (*[int.from_bytes(png[i:i + 4], "big") for i in (16, 20)], png[24], png[25])
        size = {2: 3, 6: 4}[kind]
        data, at = b"", 8
        while at < len(png):
            length = int.from_bytes(png[at:at + 4], "big")
            if png[at + 4:at + 8] == b"IDAT":
                data += png[at + 8:at + 8 + length]
            at += length + 12
        raw, line = zlib.decompress(data), bytearray(width * size)
        for row in range(int(y * height) + 1):
            start = row * (width * size + 1)
            method, new = raw[start], bytearray(raw[start + 1:start + 1 + width * size])
            if method:
                for i in range(len(new)):
                    left = new[i - size] if i >= size else 0
                    corner = line[i - size] if i >= size else 0
                    if method == 1:
                        guess = left
                    elif method == 2:
                        guess = line[i]
                    elif method == 3:
                        guess = (left + line[i]) // 2
                    else:
                        p = left + line[i] - corner
                        guess = min((abs(p - left), 0, left), (abs(p - line[i]), 1, line[i]), (abs(p - corner), 2, corner))[2]
                    new[i] = (new[i] + guess) & 255
            line = new
        i = int(x * width) * size
        return tuple(line[i:i + 3])

    def shows_site(self, name="last"):
        red, green, blue = self.pixel(0.1, 0.35, name)
        return green > 120 and red < 60 and blue < 60

    def touch(self, x, y):
        shell(f"input tap {int(x * self.width)} {int(y * self.height)}")

    def press(self, text, tries=5):
        """Touch the button with this text."""
        for _ in range(tries):
            shell("uiautomator dump /sdcard/view.xml", check=False)
            view = shell("cat /sdcard/view.xml", check=False)
            found = re.search(rf'text="{re.escape(text)}"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', view, re.I)
            if found:
                left, top, right, bottom = map(int, found.groups())
                shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")
                return True
            time.sleep(1)
        return False

    def text(self):
        shell("uiautomator dump /sdcard/view.xml", check=False)
        # In single quotes when the text itself has a double one.
        found = re.finditer(r"""text=(["'])(.*?)\1""", shell("cat /sdcard/view.xml", check=False), re.S)
        return " ".join(text[2] for text in found)

    def front(self):
        line = re.search(r"(?:topResumedActivity|ResumedActivity)\S*[:=].*", shell("dumpsys activity activities"))
        return line.group(0) if line else ""

    def state(self):
        return shell(f"content call --uri {DOOR} --method state")

    def locked(self):
        """With the weak lock Android asks first, on a slow tablet a minute late."""
        if "locked=true" in self.state():
            return True
        if not self.full:
            for x, y in ((0.592, 0.954), (0.626, 0.872)):  # "Got it" on Android 14 and up, and on 10
                self.touch(x, y)
        return False

    def ready(self, name):
        """The site is on the screen."""
        if "Not Responding" in shell("dumpsys window windows", check=False):
            self.press("Wait", 1)  # the emulator is slow, not the kiosk
        self.locked()
        if self.shows_site(name):
            return True
        if not self.full:
            self.press("Got it", 1)  # Android explains the full screen, once
        return False

    def type(self):
        """The "g" on the tablet's own keyboard."""
        self.touch(0.45, 0.665)

    def ask_for_pin(self):
        x, y = int(self.width * 0.03), int(self.height * 0.03)
        shell("; ".join([f"input tap {x} {y}"] * 3))

    def enter_pin(self):
        expect("the staff exit", all(self.press(key) for key in ("1", "2", "3", "4", "OK")))
        wait("the PIN opens the tablet", lambda: APP not in self.front(), 30)


def connect():
    for port in (SITE, OTHER):
        adb("reverse", f"tcp:{port}", f"tcp:{port}")


def started():
    adb("wait-for-device")
    wait("Android started", lambda: shell("getprop sys.boot_completed", check=False) == "1", 400)
    time.sleep(15)


def opens(tablet, what, action, name, seconds=90):
    before = len(hits)
    action()
    wait(f"{what}: the kiosk asks for the site", lambda: "/stored" in hits[before:], seconds)
    wait(f"{what}: the site is on the screen", lambda: tablet.ready(name), 30)
    return next(hit for hit in hits[before:] if hit.startswith("/found"))


def open_icon():
    shell(f"am start -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n {APP}/.OpenActivity")


def only_the_apk(tablet, args):
    """Without a computer, as on a tablet that somebody also uses for other things."""
    adb("install", str(args.apk))
    shell("input keyevent HOME")
    time.sleep(3)
    expect("the home screen stays the tablet's own", not re.search(f"{APP}|Resolver", tablet.front()))
    open_icon()
    time.sleep(5)
    tablet.press("Got it")  # Android explains the full screen, once
    wait("a new app shows the settings to change", lambda: "Staff exit" in tablet.text(), 60)
    tablet.pixel(0.1, 0.35, "1-settings")
    shell("input text localhost")
    expect("Start", tablet.press("Start"))
    wait("a wrong address is refused", lambda: "must be a web address" in tablet.text(), 20)
    tablet.pixel(0.1, 0.35, "2-refused")
    shell("input keyevent " + "DEL " * len("localhost"))
    for line in (f"http://localhost:{SITE}/", "pin=1234", "exit_taps=3", "device_id=simulated"):
        shell(f"input text {line}; input keyevent ENTER")
    tablet.pixel(0.1, 0.35, "3-typed")
    opens(tablet, "after Start", lambda: expect("Start", tablet.press("Start")), "4-start")
    wait("the screen is pinned", tablet.locked, 120)
    opens(tablet, "after the app is killed", lambda: shell(f"kill -9 $(pidof {APP})"), "5-killed")
    wait("the screen is pinned again", tablet.locked, 120)
    tablet.ask_for_pin()
    tablet.enter_pin()
    shell("input keyevent HOME")
    time.sleep(3)
    expect("after the staff exit the tablet is a normal one", APP not in tablet.front())
    opens(tablet, "the kiosk's icon", open_icon, "6-icon")


def use(tablet, args):
    settings = pathlib.Path(tempfile.mkdtemp())
    write = lambda idle, saver: (settings / "kiosk.ini").write_text(
        f"url = http://localhost:{SITE}/\ndevice_id = simulated\npin = 1234\nexit_taps = 3\n"
        f"idle_reset_seconds = {idle}\nscreensaver_seconds = {saver}\n"
        f"connectivity_check_url = http://localhost:{SITE}/check\n")
    # The Windows script on every other Android version: that way each script sees both locks.
    windows = int(shell("getprop ro.build.version.sdk")) % 2 == 0
    script = ["pwsh", "-File", HERE.parent / "setup/setup-usb.ps1"] if windows else [HERE.parent / "setup/setup-usb.sh"]
    set_up = lambda: print(subprocess.run([*script, args.apk, settings], check=True,
                                          capture_output=True, text=True, timeout=300).stdout[-600:], flush=True)
    full = args.lock == "full"
    if not full:
        shell("pm create-user somebody")  # as with an account: no full lock

    write(0, 0)
    (settings / "kiosk-offline.mp4").write_text("no video")  # the app's own one plays instead
    found = opens(tablet, "after the USB set-up", set_up, "1-start")
    expect("a new kiosk has no data", found == "/found?")
    expect("a page without a background is white", min(tablet.pixel(0.1, 0.95)) > 200)
    expect("a site with a light and a dark design is light", "/dark" not in hits)
    expect(f"the lock is {args.lock}", f"lock={args.lock}" in tablet.state())
    wait("the tablet is locked", tablet.locked, 120)

    for key in ("HOME", "APP_SWITCH", "BACK"):
        shell(f"input keyevent {key}")
        time.sleep(2)
        expect(f"{key} does nothing", APP in tablet.front() and tablet.shows_site())
    shell(f"input swipe {tablet.width // 2} 1 {tablet.width // 2} {tablet.height // 2}")
    time.sleep(1)
    expect("a swipe from the top opens nothing", tablet.shows_site("2-swipe"))
    shell("am start -a android.settings.SETTINGS", check=False)
    time.sleep(3)
    expect("no other app comes up", APP in tablet.front())

    # The web view Android 10 came with cannot do better; see "Known limitations".
    clean = ("/found?", "/found?cache") if shell("getprop ro.build.version.sdk") == "29" else ("/found?",)
    wait("a box from the page does not stay", lambda: "/no-box" in hits, 10)
    before = len(hits)
    tablet.touch(0.4, 0.52)
    shell(f"input swipe {tablet.width // 2} {tablet.height * 52 // 100} {tablet.width // 2} {tablet.height * 52 // 100} 1500")
    time.sleep(2)
    expect("a link to another server does nothing", not other_hits and tablet.shows_site("3-link"))
    for what, y in (("a download", 0.62), ("a file picker", 0.72)):
        tablet.touch(0.33, y)
        time.sleep(3)
        expect(f"{what} opens nothing", APP in tablet.front() and tablet.shows_site("3-link"))
    tablet.touch(0.5, 0.22)
    wait("the tablet's keyboard opens", lambda: "mInputShown=true" in shell("dumpsys input_method"), 20)
    shell("input text hi")
    wait("typing works", lambda: "/typed?hi" in hits, 10)
    tablet.pixel(0.1, 0.35, "4-keyboard")

    found = opens(tablet, "after the page crashes", lambda: shell("pkill -9 -f sandboxed_process"), "5-crashed")
    expect(f"for the same visitor the data stays: {found}", "local,database" in found)  # Android saves cookies only every 30 s
    found = opens(tablet, "after the app is killed", lambda: shell(f"kill -9 $(pidof {APP})"), "6-killed")
    expect(f"a new start deletes the data: {found}", found in clean)
    wait("it is locked again", tablet.locked, 120)

    def hang():
        time.sleep(60)  # after two crashes in a minute the offline video plays for a while
        shell("pkill -STOP -f sandboxed_process")
        for _ in range(8):
            tablet.touch(0.8, 0.8)
            time.sleep(2)
    opens(tablet, "after the page hangs", hang, "7-hung", 60)

    adb("reverse", "--remove", f"tcp:{SITE}")
    wait("without a connection the offline video plays",
         lambda: not tablet.shows_site() and max(tablet.pixel(0.1, 0.1, "8-offline")) > 20, 120)
    cached = hits.count("/cached.js")
    opens(tablet, "with the connection back", connect, "9-online")
    expect("the browser keeps files", hits.count("/cached.js") == cached)

    write(15, 30)
    opens(tablet, "after new settings", set_up, "10-settings")
    cached = hits.count("/cached.js")
    before = len(hits)
    wait("after 15 s without a touch the site opens again", lambda: "/stored" in hits[before:], 40)
    found = next(hit for hit in hits[before:] if hit.startswith("/found"))
    expect(f"and nothing is left of the last visitor: {found}", found in clean)
    expect("not even a kept file", hits.count("/cached.js") == cached + 1)
    wait("after 30 s the screen saver plays", lambda: not tablet.shows_site("11-screensaver"), 40)
    time.sleep(2)
    expect("it is a picture, not black", max(tablet.pixel(0.1, 0.1, "11-screensaver")) > 20)
    before = len(hits)
    found = opens(tablet, "after a touch on the screen saver", lambda: tablet.touch(0.4, 0.52), "12-touched")
    expect(f"without the last visitor's data: {found}", found in clean)
    wait("the page's box is gone; it would close the keyboard", lambda: "/no-box" in hits[before:], 10)
    before = len(hits)
    tablet.touch(0.5, 0.22)
    wait("the keyboard opens again", lambda: "mInputShown=true" in shell("dumpsys input_method"), 20)
    time.sleep(4)  # it slides in; a touch before that would hit the page and close it
    expect("the keyboard stays open", "mInputShown=true" in shell("dumpsys input_method"))
    for _ in range(6):
        tablet.type()
        time.sleep(3)
    tablet.pixel(0.1, 0.35, "12-typed")
    expect(f"typing on the tablet's keyboard reaches the site: {hits[before:]}",
           any(hit.startswith("/typed?") for hit in hits[before:]))
    expect("and counts as using it", "/stored" not in hits[before:])
    if full:  # with the weak lock Android's lock screen comes up
        write(600, 0)  # no screen saver, or it would be there when the tablet wakes up
        opens(tablet, "without the screen saver", set_up, "12-no-saver")
        before = len(hits)
        shell("input keyevent SLEEP")
        wait("when the tablet sleeps, the site opens again at once", lambda: "/stored" in hits[before:], 10)
        found = next(hit for hit in hits[before:] if hit.startswith("/found"))
        expect(f"without the last visitor's data: {found}", found in clean)
        time.sleep(75)  # longer than the kiosk waits for a page
        shell("input keyevent WAKEUP")
        wait("and it is there when the tablet wakes up", lambda: tablet.shows_site("12-awake"), 20)
        shell("input keyevent SLEEP")
        adb("reverse", "--remove", f"tcp:{SITE}")
        time.sleep(75)  # the connection check fails twice
        before = len(hits)
        connect()
        shell("input keyevent WAKEUP")
        wait("also when it had no connection while it slept", lambda: tablet.shows_site("12-awake-again"), 10)
        expect("because it asked for the site again", "/" in hits[before:])

    write(0, 0)

    def update():
        adb("install", "-r", str(args.apk))
        if not full:
            # For a moment the old version is still pinned, and Android 16 opens nothing else.
            wait("the old version is gone", lambda: "mLockTaskModeState=NONE" in shell("dumpsys activity activities"), 20)
            open_icon()
    opens(tablet, "after an update", update, "13-update")
    write(0, 1)
    set_up()
    wait("broken settings show what is wrong", lambda: "screensaver_seconds" in tablet.text(), 60)
    tablet.pixel(0.1, 0.35, "14-broken")
    write(0, 0)
    opens(tablet, "after the settings are right again", set_up, "15-right")

    def restart():
        adb("reboot")
        time.sleep(10)
        started()
        connect()
    opens(tablet, "after a restart of the tablet", restart, "16-restart", 200)
    wait("it is locked again", tablet.locked, 120)

    tablet.ask_for_pin()
    expect("three taps in the corner ask for the PIN", all(tablet.press(key) for key in ("4", "3", "2", "1")))
    tablet.pixel(0.1, 0.35, "17-pin")
    tablet.press("OK")
    wait("a wrong PIN is refused", lambda: "Wrong PIN" in tablet.text(), 20)
    tablet.enter_pin()
    shell("input keyevent HOME")
    time.sleep(3)  # it may come up for a moment, but must leave again
    wait("the home button does not bring the kiosk back", lambda: APP not in tablet.front(), 15)
    opens(tablet, "the kiosk's icon", open_icon, "18-icon")

    logs = shell(f"content read --uri {DOOR}/logs")
    for event in ("app.start", "config.applied", "config.error", "nav.blocked", "webview.crash", "net.offline", "health.sample"):
        expect(f"the log has {event}", f'"{event}"' in logs)
    expect("the app itself never failed", "crash.panic" not in logs)
    expect("the other server never got a request", not other_hits)
    if full:
        shell(f"content call --uri {DOOR} --method release")
        # Android starts the app again, so the first answer can be missing.
        wait("the tablet can be given back", lambda: "lock=weak" in tablet.state(), 20)
        return
    before = len(hits)
    tablet.ask_for_pin()
    tablet.enter_pin()
    open_icon()
    wait("the kiosk is back", lambda: "/stored" in hits[before:], 60)
    time.sleep(3)
    for x, y in ((0.516, 0.955), (0.551, 0.873)):  # "No thanks" on Android 14 and up, and on 10
        tablet.touch(x, y)
    time.sleep(3)
    expect("without pinning the site is there, too", "locked=false" in tablet.state() and tablet.shows_site("19-declined"))
    wait("after a while it asks again", lambda: tablet.ready("19-declined") and "locked=true" in tablet.state(), 90)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--apk", type=pathlib.Path, required=True)
    parser.add_argument("--screens", type=pathlib.Path, required=True)
    parser.add_argument("--lock", choices=("full", "weak", "apk"), required=True,
                        help="apk: only the app, set up on the tablet itself")
    args = parser.parse_args()
    args.screens.mkdir(parents=True, exist_ok=True)
    for port in (SITE, OTHER):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Site)
        threading.Thread(target=server.serve_forever, daemon=True).start()
    started()
    wait("adb runs as root", lambda: "root" in adb("root", check=False), 60)
    adb("wait-for-device")
    connect()
    # The emulator of Android 10 sometimes does not come back from a deep sleep. The screen still goes off.
    shell("echo test > /sys/power/wake_lock")
    # The simulated tablet with Android 16 has a real keyboard, and Android then hides its own.
    shell("settings put secure show_ime_with_hard_keyboard 1")
    shell("settings put global hide_error_dialogs 1")  # a slow emulator: "System UI isn't responding"
    tablet = Tablet(args.screens, args.lock == "full")
    try:
        (only_the_apk if args.lock == "apk" else use)(tablet, args)
    except BaseException:
        tablet.pixel(0.5, 0.5, "failed")
        (args.screens / "kiosk.jsonl").write_text(shell(f"content read --uri {DOOR}/logs", check=False))
        (args.screens / "logcat.txt").write_text(shell("logcat -d", check=False))
        print(shell("dumpsys power | grep -E 'mWakefulness=|mStayOn=|mScreenBrightnessOverride|SCREEN_BRIGHT|mUserActivitySummary';"
                    "dumpsys window | grep -E 'mCurrentFocus|KeyguardShowing|mAwake|mDreaming|screenState'; dumpsys activity top | grep -A60 'View Hierarchy' | cut -c1-160", check=False))
        print(tablet.front(), tablet.state(), sep="\n")
        print(shell(f"content read --uri {DOOR}/logs | tail -20", check=False))
        print(shell("logcat -d -t 4000 | grep -E 'kiosk|AndroidRuntime|chromium|DEBUG|LockTask' | tail -80", check=False))
        raise
    print("PASSED")


if __name__ == "__main__":
    main()
