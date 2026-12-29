# Linux kiosk

For PCs with Ubuntu 24.04 LTS or 26.04 LTS, 64-bit Intel or AMD. Ubuntu Server is the better
start, because it has no desktop; Ubuntu Desktop works too. Run every command as root on a PC that
is only used as a kiosk:

```sh
apt update
apt install ./kiosk_*_amd64.deb
```

The kiosk runs in cage, a small window manager that shows one program on the whole screen and has
no desktop behind it.

## 1. Settings

The package brings examples only. Your settings stay as they are when you update the package.

```sh
install -m 0640 /usr/share/kiosk/kiosk.ini.example /etc/kiosk/kiosk.ini
install -m 0640 /usr/share/kiosk/kiosk-config.json.example /etc/kiosk/kiosk-config.json
nano /etc/kiosk/kiosk.ini
```

Set the address of the site in `kiosk.ini`. The [README](../../README.md#settings) explains the
settings. For the staff exit, make the hash of your PIN with
`/usr/lib/kiosk/kioskctl hash-pin 4291`. The offline video goes to
`/etc/kiosk/kiosk-offline.mp4`.

After a later change: `systemctl restart kiosk`.

**Logs.** Without a Google key they stay in `/var/lib/kiosk/spool`: `main` has those of the
app, `launcher` those of the watchdog. To send them to Google Cloud, use a key for this device
only, with nothing but `logging.logWriter`, and turn on the `credential` line in `kiosk.ini`:

```sh
/usr/lib/kiosk/kiosk-provision-credential /path/to/device-key.json
```

A key file that other users can read is not used: the site still shows, and the log has a
`config.warn` for `kiosk.credential`.

## 2. Screen and log-in

The first line keeps the login screen of Ubuntu Desktop from starting; it would take the screen.
The others remove the text log-ins that a keyboard could reach:

```sh
systemctl set-default multi-user.target
mkdir -p /etc/systemd/logind.conf.d
printf '[Login]\nNAutoVTs=0\nReserveVT=0\nIdleAction=ignore\n' > /etc/systemd/logind.conf.d/kiosk.conf
systemctl mask getty@.service getty@tty1.service
```

Restart the PC. The kiosk is on the screen a few seconds after the start. cage does not switch to
another text screen with Ctrl+Alt+F1 to F12.

After this the staff exit is the only way out on the PC itself, and it ends at an empty screen. To
service the PC, use SSH if your network allows it, or start it from a USB stick.

## 3. Sleep and updates

The package cannot be installed next to the usual screen savers. Turn off sleep, and choose
yourself when the browser part is updated:

```sh
systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
apt-mark hold libwebkit2gtk-4.1-0
```

**The hold also stops security updates of the browser part.** Update it regularly, together with
the kiosk:

```sh
apt-mark unhold libwebkit2gtk-4.1-0
apt update && apt upgrade
apt install ./kiosk_*_amd64.deb
apt-mark hold libwebkit2gtk-4.1-0
reboot
```

If the screen freezes and does not recover within a minute, turn the PC off and on.

## 4. On-screen keyboard

The kiosk brings its own (English layout) and opens it for every text field. It does not open for
fields inside a frame from another page. Try every field of your site.

## 5. An account of its own

By default the kiosk runs as root, which needs no further setup. An account of its own is safer:
somebody who breaks into the browser then does not own the whole PC.

```sh
apt install -y seatd
adduser --system --group --home /var/lib/kiosk --no-create-home kiosk
chown -R kiosk:kiosk /var/lib/kiosk
chown -R root:kiosk /etc/kiosk
mkdir -p /etc/systemd/system/kiosk.service.d
cat > /etc/systemd/system/kiosk.service.d/account.conf <<'END'
[Unit]
Wants=seatd.service
After=seatd.service
[Service]
User=kiosk
SupplementaryGroups=video input render
END
systemctl daemon-reload
```

If you use a Google key, give it to that account, and again after you replace the key:
`chown kiosk: /etc/kiosk/kiosk-credential.json`. Then `systemctl restart kiosk`.

## 6. Check

```sh
systemctl status kiosk --no-pager
grep -rl egress.filter_absent /var/lib/kiosk/spool
```

The kiosk must be active, and the second command must find nothing. An `egress.filter_absent` in
the log means that the addresses the site loads from are not limited. The very first page after a
start can load before the limit is ready.

Every pull request installs the package on both Ubuntu versions in a virtual PC, with the commands
of this page, and tries the start, the keyboard, an update and the staff exit
([`test-vm.py`](test-vm.py)). It cannot try your screen, touch device or graphics card: use the
[hardware checklist](../../docs/testing/linux-hardening-checklist.md) for those.
