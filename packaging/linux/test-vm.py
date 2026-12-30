#!/usr/bin/env python3
"""Install the package in a virtual Ubuntu PC and use the kiosk as a visitor and as staff would.
With --soak it plays the offline video for that many minutes instead.

Needs /dev/kvm, qemu-system-x86 and cloud-image-utils. Screenshots go to --screens.
"""
import argparse
import array
import http.server
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import threading
import time
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
WIDTH, HEIGHT = 1280, 800
GREEN = (0, 160, 0)
SSH_PORT = 2222
SITE_PORT = 8000
# The page tells where the "a" key of the on-screen keyboard is, and what was typed.
PAGE = """<!doctype html><meta name=viewport content="width=device-width">
<body style="margin:0;background:rgb(0,160,0)">
<input id=field style="position:fixed;left:440px;top:200px;width:400px;height:60px;font-size:30px">
<input type=file style="position:fixed;left:440px;top:300px;width:400px;height:60px;font-size:30px">
<img src=/never hidden>
<input type=date style="position:fixed;left:440px;top:20px;width:400px;height:60px">
<script>
fetch('/loaded');
fetch('/at' + location.pathname);
fetch('/found?' + [document.cookie, localStorage.k].filter(Boolean));
const sound = new AudioContext(), tone = sound.createOscillator();
tone.connect(sound.destination);
tone.start(); // 440 Hz
field.oninput = () => fetch('/typed?' + encodeURIComponent(field.value));
let told = false;
setInterval(() => fetch('/order').then(r => r.text()).then(eval), 1000);
setInterval(() => {
  const key = [...document.querySelectorAll('#kiosk-osk button')].find(b => b.textContent === 'a');
  if (!key || told) return;
  const r = key.getBoundingClientRect();
  told = true;
  fetch('/key?' + Math.round(r.x + r.width / 2) + ',' + Math.round(r.y + r.height / 2));
}, 300);
</script>"""

hits = []
orders = []  # scripts that the page fetches and runs
trouble = ""  # "broken": the page is a server error. "silent": it never comes.


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.partition("?")[0]
        if path == "/never" or path == "/" and trouble == "silent":
            hits.append(path)
            time.sleep(3600)
        body = PAGE.encode() if path in ("/", "/form", "/private") else b""
        if path == "/order":
            body = orders.pop(0).encode() if orders else b""
        else:
            hits.append(urllib.parse.unquote(self.path))
        broken = path == "/" and trouble == "broken"
        self.send_response(401 if path == "/private" else 502 if broken else 200)
        if path == "/private":
            self.send_header("WWW-Authenticate", 'Basic realm="staff"')
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def start_site():
    site = http.server.ThreadingHTTPServer(("127.0.0.1", SITE_PORT), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    return site


def wait(what, check, seconds=120):
    deadline = time.time() + seconds
    while time.time() < deadline:
        result = check()
        if result:
            print(f"ok: {what}", flush=True)
            return result
        time.sleep(1)
    raise SystemExit(f"FAILED: {what} (waited {seconds} s; the site got {hits[-5:]})")


class Pc:
    def __init__(self, work, image, screens):
        self.work, self.screens = work, screens
        key = work / "key"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
        (work / "user-data").write_text(
            "#cloud-config\nssh_authorized_keys:\n - " + (work / "key.pub").read_text()
        )
        (work / "meta-data").write_text("instance-id: kiosk\nlocal-hostname: kiosk\n")
        subprocess.run(
            ["cloud-localds", work / "seed.img", work / "user-data", work / "meta-data"], check=True
        )
        disk = work / "disk.qcow2"
        subprocess.run(
            ["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", image.resolve(), disk, "12G"],
            check=True,
        )
        self.process = subprocess.Popen(
            [
                "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", "4096",
                "-drive", f"file={disk},if=virtio",
                "-drive", f"file={work}/seed.img,if=virtio,format=raw",
                "-nic", f"user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:{SSH_PORT}-:22",
                "-device", f"virtio-vga,xres={WIDTH},yres={HEIGHT}",
                "-device", "virtio-multitouch-pci", "-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci",
                "-audiodev", f"wav,id=sound,path={work}/sound.wav",
                "-device", "intel-hda", "-device", "hda-output,audiodev=sound",
                "-display", "none", "-serial", f"file:{screens}/console.txt",
                "-qmp", f"unix:{work}/qmp,server=on,wait=off",
            ]
        )
        wait("the virtual PC runs", (work / "qmp").exists, 20)
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(str(work / "qmp"))
        self.lines = self.socket.makefile()
        self.lines.readline()
        self.qmp("qmp_capabilities")

    def qmp(self, command, **arguments):
        self.socket.sendall(json.dumps({"execute": command, "arguments": arguments}).encode() + b"\n")
        for line in self.lines:
            answer = json.loads(line)
            if "error" in answer:
                raise SystemExit(f"FAILED: {command}: {answer['error']}")
            if "return" in answer:
                return answer["return"]

    def run(self, script, check=True):
        """Run a script as root in the virtual PC."""
        done = subprocess.run(
            ["ssh", "-i", self.work / "key", "-p", str(SSH_PORT), "-o", "StrictHostKeyChecking=no",
             "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=5",
             "ubuntu@127.0.0.1", "sudo bash -euo pipefail -s"],
            input=script, text=True, capture_output=True, timeout=900,
        )
        if check and done.returncode:
            raise SystemExit(f"FAILED: {script}\n{done.stdout[-3000:]}\n{done.stderr[-3000:]}")
        return done.stdout.strip() if check else done.returncode == 0

    def copy(self, *files):
        subprocess.run(
            ["scp", "-q", "-i", self.work / "key", "-P", str(SSH_PORT), "-o", "StrictHostKeyChecking=no",
             "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", *files, "ubuntu@127.0.0.1:"],
            check=True,
        )

    def restart(self):
        before = self.run("cat /proc/sys/kernel/random/boot_id")
        self.run("systemctl reboot", check=False)

        def is_new():
            try:
                now = subprocess.run(
                    ["ssh", "-i", self.work / "key", "-p", str(SSH_PORT), "-o", "StrictHostKeyChecking=no",
                     "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=5",
                     "ubuntu@127.0.0.1", "cat /proc/sys/kernel/random/boot_id"],
                    text=True, capture_output=True, timeout=20)
            except subprocess.TimeoutExpired:
                return False
            return now.returncode == 0 and now.stdout.strip() != before

        wait("the virtual PC restarted", is_new, 180)

    def touch(self, x, y):
        position = {"x": x * 32767 // WIDTH, "y": y * 32767 // HEIGHT}

        def contact(kind, axis="x", value=0, tracking=0):
            return {"type": "mtt", "data": {"type": kind, "slot": 0, "tracking-id": tracking,
                                            "axis": axis, "value": value}}

        pressed = lambda down: {"type": "btn", "data": {"button": "touch", "down": down}}
        self.qmp("input-send-event", events=[
            contact("begin"), pressed(True), *(contact("data", a, v) for a, v in position.items())])
        time.sleep(0.05)
        self.qmp("input-send-event", events=[contact("end", tracking=-1), pressed(False)])
        time.sleep(0.15)

    def right_click(self, x, y):
        button = lambda down: {"type": "btn", "data": {"button": "right", "down": down}}
        position = {"x": x * 32767 // WIDTH, "y": y * 32767 // HEIGHT}
        self.qmp("input-send-event", events=[
            {"type": "abs", "data": {"axis": a, "value": v}} for a, v in position.items()])
        self.qmp("input-send-event", events=[button(True)])
        self.qmp("input-send-event", events=[button(False)])

    def keys(self, *names):
        self.qmp("send-key", keys=[{"type": "qcode", "data": name} for name in names])

    def screen(self, name):
        """Save the screen and return a function that gives the colour of a point."""
        picture = self.work / "screen.ppm"
        self.qmp("screendump", filename=str(picture))
        self.qmp("screendump", filename=f"{self.screens}/{name}.png", format="png")
        kind, size, _, pixels = picture.read_bytes().split(b"\n", 3)
        width, height = map(int, size.split())
        assert (kind, width, height) == (b"P6", WIDTH, HEIGHT), (kind, width, height)
        return lambda x, y: tuple(pixels[3 * (y * width + x):][:3])


def plays_the_tone(pc):
    """The last second of what the sound card got: 44100 times two numbers of 2 bytes."""
    with open(pc.work / "sound.wav", "rb") as file:
        size = (file.seek(0, os.SEEK_END) - 44) // 4 * 4  # 44: the start of the file
        if size < 44100 * 4:
            return False
        file.seek(44 + size - 44100 * 4)
        left = array.array("h", file.read(44100 * 4))[::2]
    return 430 < sum(a < 0 <= b for a, b in zip(left, left[1:])) < 450


def is_green(colour):
    return all(abs(a - b) < 12 for a, b in zip(colour, GREEN))


def average(pc, name):
    """The average colour of the screen."""
    at = pc.screen(name)
    points = [at(x, y) for x in range(20, WIDTH, 60) for y in range(20, HEIGHT, 60)]
    return [sum(channel) / len(points) for channel in zip(*points)]


def is_screensaver(colour):  # purple
    red, green, blue = colour
    return red > green + 3 and blue > green + 3


def is_offline_video(colour):  # blue
    red, green, blue = colour
    return blue > green + 3 > red + 6


def opens(pc, what, action, screen):
    """`action` must make the kiosk open the site and show it."""
    hits.clear()
    action()
    # Not "/": the kiosk also asks for that to check the connection.
    wait(f"{what}: the kiosk opens the site", lambda: "/loaded" in hits, 120)
    wait(f"{what}: the site is on the screen", lambda: is_green(pc.screen(screen)(640, 600)), 30)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--image", type=pathlib.Path, required=True)
    parser.add_argument("--deb", type=pathlib.Path, required=True)
    parser.add_argument("--screens", type=pathlib.Path, required=True)
    parser.add_argument("--soak", type=int, metavar="MINUTES")
    parser.add_argument("--video", choices=["offline", "screensaver"], default="offline")
    args = parser.parse_args()
    args.screens.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory() as work:
        pc = Pc(pathlib.Path(work), args.image, args.screens)
        try:
            install(pc, args.deb)
            if args.soak:
                soak(pc, args.soak, args.video)
            else:
                use(pc, args.deb)
        except BaseException:
            pc.screen("failed")
            subprocess.run(["ssh", "-i", pc.work / "key", "-p", str(SSH_PORT), "-o", "StrictHostKeyChecking=no",
                            "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "ubuntu@127.0.0.1",
                            "uname -r; ls -l /dev/dri /dev/input; sudo systemctl status kiosk --no-pager;"
                            " sudo journalctl -b -u kiosk --no-pager | tail -80;"
                            " sudo sh -c 'cat /var/lib/kiosk/spool/*/*/*.jsonl' | tail -20"])
            raise
        finally:
            pc.process.kill()
    print("PASSED")


# Ubuntu is just installing its own updates.
UPDATES = """python3 -c '
import fcntl, time
locks = [open(f"/var/lib/dpkg/{name}", "w") for name in ("lock-frontend", "lock")]
for lock in locks: fcntl.lockf(lock, 2)
time.sleep(25)' >/dev/null 2>&1 &
        sleep 2"""


def install(pc, deb):
    wait("Ubuntu started", lambda: pc.run("cloud-init status --wait || true", check=False), 300)
    print(pc.run(". /etc/os-release; echo $PRETTY_NAME; uname -r"), flush=True)
    pc.copy(deb, HERE / "container-assertions.sh")
    pc.run("export DEBIAN_FRONTEND=noninteractive; apt-get update -q;"
           f" apt-get install -yq ./{deb.name}")
    pc.run(f"KIOSK_DEB={deb.name} bash container-assertions.sh")
    print("ok: the package is installed", flush=True)

    assert pc.run("systemctl is-active kiosk || true") == "inactive", "it took the screen without settings"
    print("ok: without settings the kiosk does not start", flush=True)
    # The log-in screen and the sound system of Ubuntu Desktop, and the sound drivers that Ubuntu
    # 24.04 leaves out for virtual PCs.
    pc.run("export DEBIAN_FRONTEND=noninteractive; apt-get install -yq --no-install-recommends gdm3 pipewire-alsa;"
           " modinfo snd_hda_intel >/dev/null || apt-get install -yq linux-modules-extra-$(uname -r)")

    said = pc.run(f"""
        {UPDATES}
        printf 'http://10.0.2.2:{SITE_PORT}/?a=1&b=2\\nab12\\n1234\\n' | kiosk-setup 2>&1
        systemctl is-enabled sleep.target || true""")
    assert "installing updates" in said and "Done." in said and said.endswith("masked"), said
    settings = pc.run("cat /etc/kiosk/kiosk.ini")
    assert f"\nurl = http://10.0.2.2:{SITE_PORT}/?a=1&b=2\n" in settings and "\npin = 1234\n" in settings, settings
    # As saved on Windows, and with a line from 0.2.0.
    pc.run(r"sed -i '1s/^/\xef\xbb\xbf/; s/$/\r/' /etc/kiosk/kiosk.ini; echo 'pin_hash = x' >>/etc/kiosk/kiosk.ini;"
           " kiosk-setup </dev/null; apt-mark showhold | grep webkit")
    assert pc.run("cat /etc/kiosk/kiosk.ini") == settings, "a second set-up changed the settings"
    pc.run(r"cd /etc/kiosk; cp -p kiosk.ini old; sed -i 's/^url = /URL\t= /' kiosk.ini; kiosk-setup </dev/null; mv old kiosk.ini")
    print("ok: kiosk-setup", flush=True)


def soak(pc, minutes, video):
    """Nobody is there, so the same video plays all the time."""
    is_video = is_offline_video
    if video == "screensaver":
        is_video = is_screensaver
        start_site()
        pc.run("sed -i 's/^screensaver_seconds = 300/screensaver_seconds = 15/' /etc/kiosk/kiosk.ini")
    pc.restart()
    wait("the video plays", lambda: is_video(average(pc, "start")), 300)
    # The program and its web processes, in MB.
    memory = "ps -eo rss=,comm= | awk '/kiosk-main|WebKit/ {sum += $1} END {print int(sum / 1024)}'"
    pid = pc.run("pgrep -x kiosk-main")
    used = []
    for minute in range(minutes):
        time.sleep(56)
        before = average(pc, "now")
        if not is_video(before):
            # Every 5 minutes the kiosk tries the site. Then the video starts again, after a moment of black.
            time.sleep(3)
            before = average(pc, "now")
        assert is_video(before), f"something else plays after {minute} minutes"
        time.sleep(2)
        assert average(pc, "now") != before, f"the video stands still after {minute} minutes"
        assert pc.run("pgrep -x kiosk-main") == pid, f"the app restarted after {minute} minutes"
        used.append(int(pc.run(memory)))
        (pc.screens / "memory.txt").write_text("\n".join(map(str, used)))
    errors = pc.run("grep -rh media.error /var/lib/kiosk/spool || true")
    assert not errors, errors
    quarter = len(used) // 4
    first, last = (sorted(part)[len(part) // 2] for part in (used[quarter : 2 * quarter], used[-quarter:]))
    print(f"memory: {first} MB in the second quarter, {last} MB in the last", flush=True)
    assert last < first * 1.1 + 20, "the memory grows"


def is_site(pc, name):
    """Nothing covers the page. Not checked: 420, where the mouse pointer can have a hint."""
    at = pc.screen(name)
    return all(is_green(at(x, y)) for x in (100, 640, 1180) for y in (100, 600, 780))


def cause_trouble(pc, kind, action, seconds):
    global trouble
    trouble = kind
    action()
    wait(f"a {kind} server gives the offline video", lambda: is_offline_video(average(pc, f"3-{kind}")), seconds)
    trouble = ""


def visitors(pc):
    """One visitor leaves things behind, the next one must not find them."""
    pc.run("sed -i 's/^idle_reset_seconds = .*/idle_reset_seconds = 20/' /etc/kiosk/kiosk.ini")
    opens(pc, "with a short time to the reset", lambda: pc.run("systemctl restart kiosk"), "3-visitor")
    assert "/found?" in hits, f"data of the last visitor: {hits}"

    pc.touch(500, 330)
    time.sleep(3)
    assert is_site(pc, "3-upload"), "the system's file window opened"
    print("ok: an upload button opens nothing", flush=True)

    pc.touch(640, 230)
    pc.keys("b")
    pc.keys("ctrl", "a")
    pc.keys("ctrl", "c")
    orders.append("location = '/private'")
    wait("a page behind a log-in asks for nothing", lambda: "/at/private" in hits, 10)
    orders.append("document.cookie = 'k=alice'; localStorage.k = 'alice'; location = '/form?name=alice'")
    wait("a form was sent", lambda: "/at/form" in hits and "/found?k=alice,alice" in hits, 10)
    opens(pc, "when nobody touches the screen", lambda: None, "3-reset")
    assert "/found?" in hits, f"data of the last visitor: {hits}"
    orders.append("history.go(-3)")
    time.sleep(3)
    assert not [h for h in hits if h.startswith("/at/") and h != "/at/"], "the last visitor's page came back"
    opens(pc, "going back from the start page", lambda: orders.append("history.back()"), "3-went-back")
    pc.touch(640, 230)
    pc.keys("ctrl", "v")
    time.sleep(2)
    typed = [h for h in hits if h.startswith("/typed?") and h != "/typed?"]
    assert not typed, f"the last visitor's copied text is still there: {typed}"
    print("ok: nothing is left of the last visitor", flush=True)

    cause_trouble(pc, "silent", lambda: None, 120)  # at the next reset
    pc.run("systemctl restart kiosk")
    opens(pc, "when the browser never says that the data is deleted",
          lambda: pc.run("sleep 10; pkill -STOP WebKitNetworkPr"), "3-frozen")

    opens(pc, "after the page crashes", lambda: pc.run("pkill -SEGV WebKitWebProces"), "3-crashed")
    time.sleep(10)
    dumps = pc.run("ls -A /var/crash /var/lib/systemd/coredump 2>/dev/null | grep -v : || true")
    assert not dumps, f"the memory of the page is on the disk: {dumps}"
    print("ok: a crash leaves no memory on the disk", flush=True)
    pc.run("sed -i 's/^idle_reset_seconds = .*/idle_reset_seconds = 180/' /etc/kiosk/kiosk.ini")
    opens(pc, "with the usual time again", lambda: pc.run("systemctl restart kiosk"), "3-restarted")


def use(pc, deb):
    site = start_site()
    opens(pc, "after a restart of the PC", pc.restart, "1-start")
    assert pc.run("systemctl is-active gdm3 || true") == "inactive", "Ubuntu Desktop's log-in screen runs"

    wait("the site makes a sound", lambda: plays_the_tone(pc), 30)
    # The virtual sound card also plays what is muted; a real one does not.
    assert "[on]" in pc.run("amixer -c0 sget Master"), "the sound is muted"

    pc.touch(640, 50)
    wait("a date field opens a calendar", lambda: not is_green(pc.screen("2-calendar")(640, 160)), 15)
    pc.touch(200, 700)
    wait("a touch elsewhere closes it", lambda: is_green(pc.screen("2-calendar-closed")(640, 160)), 15)

    pc.touch(640, 230)
    x, y = wait("touching a field opens the keyboard",
                lambda: [h for h in hits if h.startswith("/key?")], 30)[0][5:].split(",")
    pc.screen("2-keyboard")
    pc.touch(int(x), int(y))
    wait("the keyboard types into the page", lambda: "/typed?a" in hits, 15)
    pc.keys("ctrl", "a")
    pc.keys("ctrl", "c")
    pc.keys("end")
    pc.keys("ctrl", "v")
    wait("a visitor can copy", lambda: "/typed?aa" in hits, 15)

    pc.right_click(640, 420)  # above the keyboard
    time.sleep(1)
    at = pc.screen("2-right-click")
    assert all(is_green(at(640 + x, 420 + y)) for x in (-60, 60) for y in (-40, 40)), "a menu opened"
    print("ok: a right click opens no menu", flush=True)

    # /never does not answer. The self-check looks after 90 seconds.
    wait("a page that never finishes loading stays",
         lambda: int(pc.run("ps -o etimes= -C kiosk-main")) > 100, 130)
    cause_trouble(pc, "broken", lambda: orders.append("location.reload()"), 30)
    opens(pc, "after the app is killed", lambda: pc.run("pkill -9 -x kiosk-main"), "3-killed")
    opens(pc, "after the page hangs", lambda: orders.append("while (true);"), "3-hung")
    wait("nothing is left of the hung page", lambda: pc.run("pgrep -c WebKitWebProces || true") == "1", 30)

    visitors(pc)

    pc.keys("ctrl", "alt", "shift", "k")
    wait("the staff shortcut opens the PIN pad", lambda: not is_green(pc.screen("3-shortcut")(640, 600)), 15)
    pc.touch(60, 760)
    wait("Back returns to the site", lambda: is_green(pc.screen("3-back")(640, 600)), 15)

    pc.run("sed -i 's/^screensaver_seconds = 300/screensaver_seconds = 15/' /etc/kiosk/kiosk.ini")
    opens(pc, "with a short time to the screen saver", lambda: pc.run("systemctl restart kiosk"), "4-restarted")
    wait("the screen saver starts", lambda: is_screensaver(average(pc, "5-screensaver")), 60)
    first = average(pc, "5-screensaver")
    time.sleep(3)
    assert average(pc, "5-screensaver") != first, "the screen saver does not move"
    opens(pc, "after touching the screen saver", lambda: pc.touch(640, 230), "6-touched")
    assert not [h for h in hits if h.startswith("/key?")], "the touch reached the site"

    wait("the screen saver starts again", lambda: is_screensaver(average(pc, "6-again")), 60)
    hits.clear()
    pc.run("pkill -9 WebKitWebProces")
    wait("after a crash during the screen saver the kiosk opens the site", lambda: "/loaded" in hits, 60)
    wait("and the screen saver comes back", lambda: is_screensaver(average(pc, "6-crashed")), 60)
    for _ in range(7):
        pc.touch(20, 20)
    time.sleep(3)
    pad = average(pc, "6-corner")
    assert not (is_green(pad) or is_screensaver(pad)), "no PIN pad"
    print("ok: seven taps on the screen saver open the PIN pad", flush=True)

    site.shutdown()
    site.server_close()
    wait("without a connection the offline video plays", lambda: is_offline_video(average(pc, "7-offline")), 300)
    first = average(pc, "7-offline")
    time.sleep(3)
    assert average(pc, "7-offline") != first, "the offline video does not move"
    hits.clear()
    start_site()
    wait("when the connection is back the kiosk opens the site", lambda: "/loaded" in hits, 120)
    wait("nobody is there, so the screen saver starts", lambda: is_screensaver(average(pc, "8-back")), 30)
    opens(pc, "after touching it", lambda: pc.touch(640, 230), "8-touched")
    pc.run("sed -i 's/^screensaver_seconds = 15/screensaver_seconds = 300/' /etc/kiosk/kiosk.ini")

    settings = "sha256sum /etc/kiosk/*"
    before = pc.run(settings)
    # Before 0.2.0 the kiosk ran as root, and so did its files.
    pc.run("chown -R root: /etc/kiosk /var/lib/kiosk")
    opens(pc, "after an update",
          lambda: pc.run(f"DEBIAN_FRONTEND=noninteractive apt-get install -yq --reinstall ./{deb.name}"),
          "9-updated")
    assert pc.run(settings) == before, "the update changed the settings"

    for _ in range(7):
        pc.touch(20, 20)
    wait("seven taps open the PIN pad", lambda: not is_green(pc.screen("10-pin")(640, 600)), 15)
    time.sleep(1)
    for x, y in [(568, 320), (640, 320), (712, 320), (568, 379), (712, 497)]:  # 1 2 3 4 OK
        pc.touch(x, y)
    wait("the PIN ends the kiosk", lambda: pc.run("systemctl is-active kiosk || true") == "inactive", 30)
    time.sleep(35)  # RestartSec=30
    assert pc.run("systemctl is-active kiosk || true") == "inactive", "the kiosk came back by itself"
    print("ok: the kiosk stays closed", flush=True)
    assert not pc.run("grep -rl egress.filter_absent /var/lib/kiosk/spool || true"), "nothing was blocked"
    warnings = pc.run("grep -rh config.warn /var/lib/kiosk/spool || true")
    assert not warnings, f"needless warnings in the log: {warnings[:900]}"

    opens(pc, "started again", lambda: pc.run("systemctl start kiosk"), "11-started")
    assert pc.run("ps -o user:20= -C kiosk-main | sort -u") == "kiosk-browser", "it runs with too many rights"
    pc.run("runuser -u kiosk-browser -- sh -c '! [ -w /etc/kiosk ] && ! [ -w /etc/kiosk/kiosk.ini ]'")

    pc.run(f"{UPDATES}\nDEBIAN_FRONTEND=noninteractive kiosk-setup --remove")
    assert pc.run("ls -d /etc/kiosk /var/lib/kiosk || true") == "", "files of the kiosk are left"
    assert not pc.run("systemctl cat kiosk", check=False), "the service is still there"
    pc.restart()
    wait("the log-in is back", lambda: pc.run("systemctl is-active gdm3 || true") == "active", 60)
    assert pc.run("systemctl is-enabled getty@.service || true") != "masked", "no text log-in"
    print("ok: the package can be removed", flush=True)


if __name__ == "__main__":
    main()
