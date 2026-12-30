# Linux kiosk

For PCs with Ubuntu 24.04 LTS or 26.04 LTS, 64-bit Intel or AMD. Ubuntu Server is the better
start, because it has no desktop; Ubuntu Desktop works too. Use a PC that is only a kiosk.

## Set up

Download `kiosk_…_amd64.deb` from the [releases](https://github.com/ptrkhh/kiosk-browser/releases). On
Ubuntu Server: `wget` and the address of the file. Then, in the folder with the file:

```sh
sudo -s
apt update
apt install openssh-server
apt install ./kiosk_*_amd64.deb
kiosk-setup
reboot
```

If `kiosk-setup` says that it is not finished, Ubuntu is probably installing its own updates. Wait a
few minutes and run it again.

`kiosk-setup` asks for the address of the site and the PIN of the staff exit: seven taps in the top
left corner, then the PIN. **After the restart nobody can log in at the PC itself**, so try SSH from
another computer first. Without SSH the only way back in is a USB stick.

What it does besides: no log-in screen and no text log-ins, no sleep, and no automatic updates of the
browser part (see below). The kiosk runs in cage, a small window manager that shows one program on
the whole screen, with an account of its own that cannot change the settings. The staff exit ends at
an empty screen.

## Settings

They are in `/etc/kiosk/kiosk.ini`; the [README](../../README.md#settings) explains them. Your own
[videos](../../README.md#videos) go in the same folder. After a change: `systemctl restart kiosk`.
For another PIN change `pin = ` there.

**Sound** comes out of the first sound card. `alsamixer -c0` changes how loud it is and `alsactl store` keeps
that. For another output, such as the speakers of a screen with HDMI, look up its card and device with
`aplay -l`. For card 0, device 3 write this line in `/etc/asound.conf` and restart the kiosk:

```
pcm.!default "plughw:0,3"
```

**Logs.** Without a Google key they stay in `/var/lib/kiosk/spool`: `main` has those of the
app, `launcher` those of the watchdog. To send them to Google Cloud, use a key for this device
only, with nothing but `logging.logWriter`. Copy it to `/etc/kiosk/kiosk-credential.json` and run
`kiosk-setup` again. A key file that other users can read is not used: the site still shows, and the
log has a `config.warn` for `kiosk-credential.json`.

## Update

The browser part, WebKitGTK, is only updated when you do it, so that it never changes under a running
kiosk. **That also stops its security updates.** Update it regularly, together with the kiosk:

```sh
apt-mark unhold libwebkit2gtk-4.1-0
apt update && apt upgrade
apt install ./kiosk_*_amd64.deb
apt-mark hold libwebkit2gtk-4.1-0
reboot
```

Use the new file of the kiosk, and delete the old one first. Your settings stay as they are. **From
0.2.0** run `kiosk-setup` before the restart: it asks for the PIN again, because it is stored in
another way now. If the screen freezes and does not recover within a minute, turn the PC off and on.

## Check

Try every field of your site by touch. The kiosk brings its own on-screen keyboard (English layout)
and opens it for every text field, but not for fields inside a frame from another page.

Over SSH:

```sh
systemctl status kiosk --no-pager
grep -rl egress.filter_absent /var/lib/kiosk/spool
```

The kiosk must be active, and the second command must find nothing. An `egress.filter_absent` in
the log means that the addresses the site loads from are not limited. The very first page after a
start can load before the limit is ready.

Every pull request installs the package on both Ubuntu versions in a virtual PC, with
`kiosk-setup`, and tries the start, the keyboard, an update and the staff exit
([`test-vm.py`](test-vm.py)). It cannot try your screen, touch device or graphics card: use the
[checklist](../../docs/testing/real-device-checklist.md) for those.

## Remove

This also deletes the settings, the logs and the Google key, and brings the log-in back:

```sh
kiosk-setup --remove
reboot
```

`apt remove kiosk` alone leaves the PC without a log-in.
