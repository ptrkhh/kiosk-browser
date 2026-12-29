# Linux kiosk

For PCs with Ubuntu 24.04 LTS or 26.04 LTS, 64-bit Intel or AMD. Ubuntu Server is the better
start, because it has no desktop; Ubuntu Desktop works too. Use a PC that is only a kiosk, and run
every command as root (`sudo -i`), in this order.

**After step 4 nobody can log in at the PC itself.** To service it later, install SSH now and try
it from another computer. Without SSH the only way back in is a USB stick.

```sh
apt update
apt install openssh-server
apt install ./kiosk_*_amd64.deb
```

The kiosk runs in cage, a small window manager that shows one program on the whole screen and has
no desktop behind it. It starts only when there is a `kiosk.ini`.

## 1. Settings

The package brings examples only. Your settings stay as they are when you update the package.

```sh
install -m 0640 /usr/share/kiosk/kiosk.ini.example /etc/kiosk/kiosk.ini
install -m 0640 /usr/share/kiosk/kiosk-config.json.example /etc/kiosk/kiosk-config.json
install -m 0644 /usr/share/kiosk/kiosk-*.mp4 /etc/kiosk/
nano /etc/kiosk/kiosk.ini
```

Set the address of the site in `kiosk.ini`. The [README](../../README.md#settings) explains the
settings. To use your own [videos](../../README.md#videos), replace the two files in `/etc/kiosk`.

This adds the staff exit to `kiosk.ini`: seven taps in the top left corner, then the PIN. Use your
own PIN instead of 4291:

```sh
printf '\n[exit_gesture]\npin_hash = %s\ntaps = 7\nregion = top-left\n' \
  "$(/usr/lib/kiosk/kioskctl hash-pin 4291)" >> /etc/kiosk/kiosk.ini
```

After a later change: `systemctl restart kiosk`.

**Logs.** Without a Google key they stay in `/var/lib/kiosk/spool`: `main` has those of the
app, `launcher` those of the watchdog. To send them to Google Cloud, use a key for this device
only, with nothing but `logging.logWriter`, and turn on the `credential` line in `kiosk.ini`:

```sh
/usr/lib/kiosk/kiosk-provision-credential /path/to/device-key.json
```

A key file that other users can read is not used: the site still shows, and the log has a
`config.warn` for `kiosk.credential`.

## 2. Sleep and updates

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

## 3. An account of its own

By default the kiosk runs as root, which needs no further setup. An account of its own is safer:
somebody who breaks into the browser then does not own the whole PC.

```sh
systemctl stop kiosk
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
`chown kiosk: /etc/kiosk/kiosk-credential.json`. If you do this step later, end it with
`systemctl start kiosk`.

## 4. Screen and log-in

The first line keeps the login screen of Ubuntu Desktop from starting; it would take the screen.
The others remove the text log-ins that a keyboard could reach:

```sh
systemctl set-default multi-user.target
mkdir -p /etc/systemd/logind.conf.d
printf '[Login]\nNAutoVTs=0\nReserveVT=0\nIdleAction=ignore\n' > /etc/systemd/logind.conf.d/kiosk.conf
systemctl mask getty@.service getty@tty1.service
reboot
```

The kiosk is on the screen a few seconds after the start. cage does not switch to another text
screen with Ctrl+Alt+F1 to F12. The staff exit ends at an empty screen; to work on the PC, use SSH
or a USB stick.

## 5. Check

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

Every pull request installs the package on both Ubuntu versions in a virtual PC, with the commands
of this page, and tries the start, the keyboard, an update and the staff exit
([`test-vm.py`](test-vm.py)). It cannot try your screen, touch device or graphics card: use the
[hardware checklist](../../docs/testing/linux-hardening-checklist.md) for those.

## 6. Remove the kiosk

This also deletes the settings, the logs and the Google key, and brings the log-in back:

```sh
apt purge -y kiosk
apt-mark unhold libwebkit2gtk-4.1-0
systemctl unmask getty@.service getty@tty1.service sleep.target suspend.target hibernate.target hybrid-sleep.target
rm -rf /etc/systemd/logind.conf.d/kiosk.conf /etc/systemd/system/kiosk.service.d /etc/kiosk /var/lib/kiosk
systemctl set-default graphical.target
reboot
```
