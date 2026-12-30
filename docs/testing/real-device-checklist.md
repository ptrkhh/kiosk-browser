# Checklist for real devices

Everything a computer can test by itself is tested for every change: on Windows, in a virtual PC with
Ubuntu 24.04 and 26.04, and on simulated tablets with Android 10, 14, 15 and 16. This list is what is
left for a person with a real device. When every row you need is right, the version can become 1.0.

Write down the device, its system version and what went wrong. Send the logs along.

## Every device

| Do this | This should happen |
|---|---|
| Put your real site in `kiosk.ini` and use it for ten minutes: every page, form and login | It works as in a normal browser. If something is missing, add its address and the site's own server to `allowlist` |
| Fill in a form by touch | The keyboard opens, does not cover the field, and types what you touch |
| Pinch with two fingers, touch and hold, swipe from every edge | The page does not zoom, no menu opens, nothing else comes up |
| Pull the network cable or turn the Wi-Fi off, then on again | The "We'll be right back" video plays, then the site comes back by itself |
| Leave it alone until the screen saver plays, then touch it | The start page opens; the last visitor's login and forms are gone |
| Do the staff exit by touch, with a wrong and with the right PIN | Only the right one ends the kiosk, and it stays closed |
| Pull the power plug and plug it in again | The kiosk comes back by itself |
| Leave it on over a weekend | The screen never goes dark, the site still works on Monday |
| With a Google key: look in Google Cloud after a day | The logs of this device are there |

## Windows

Set the PC up with `setup.ps1` first, as in the [guide](../../packaging/windows/README.md).

| Do this | This should happen |
|---|---|
| Run `setup.ps1` on your edition of Windows and restart twice | No question is unclear. Windows signs in and the kiosk fills the screen; only the first time the Start menu is over it. With a Google key the log has no `token.error` |
| Swipe in from every edge with one finger, then with three and four fingers | Nothing of Windows opens |
| Get out as staff, sign in as administrator, restart | It works as the [guide](../../packaging/windows/README.md#getting-out) says, and the kiosk comes back |
| Leave the PC on until Windows has installed an update that needs a restart | It restarts at night and the kiosk comes back, with no question and no locked screen |
| Run `setup.ps1 -Remove` and restart | Windows asks who signs in, and swipes work again |
| Click into a field with a mouse, then touch it | Only the touch opens the keyboard, and only one keyboard |
| With a keyboard: Windows key, Alt+Tab, Alt+F4, Ctrl+Alt+Del | What [`lockdown.md`](../../packaging/windows/lockdown.md#test-it-at-the-device) says for your edition |

## Ubuntu PC

| Do this | This should happen |
|---|---|
| Run `kiosk-setup` on an empty PC, as in [`lockdown.md`](../../packaging/linux/lockdown.md) | No question is unclear and nothing fails |
| Touch the four corners and a small button | The touch lands where your finger is |
| Look at a video or an animation on the site | It is smooth and complete |
| With a keyboard: Ctrl+Alt+F1 to F7, Ctrl+Alt+Del | No log-in and no other screen |

## Android tablet

| Do this | This should happen |
|---|---|
| On a tablet you also use yourself: open `kiosk-android.apk`, change the address, touch **Start** | The site opens and Android asks to pin the screen. After the staff exit the tablet is a normal one again |
| Set up an empty tablet with the USB script from Windows | The script says that the tablet is locked |
| Only if you want to use the QR code: set up an empty tablet with it. Google may refuse the kiosk, see [the guide](../../android/README.md#full-lock-with-a-qr-code) | The tablet loads the app, and the kiosk starts locked with your settings. If it says "App blocked to protect your device", write that down and use USB |
| Press home, back, the app switcher, the power button; hold the power button | Nothing but the kiosk. The power menu does not open |
| Turn the tablet | The site fills the screen |
| Use the camera, microphone or location if your site needs them | They work if `kiosk.ini` allows them |
| Update with a newer `kiosk-android.apk` | The kiosk comes back with the same settings |
