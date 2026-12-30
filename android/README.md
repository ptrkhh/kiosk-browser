# Android tablets

For tablets with Android 10 or newer. The app is `kiosk-android.apk`. It uses the tablet's own web
view, so keep **Android System WebView** (or Chrome) up to date.

| Lock | What it does | How you get it |
|---|---|---|
| **Full** | Home, back, notifications, other apps and safe mode are blocked. The kiosk starts with the tablet. | An empty tablet, set up with USB |
| **Weak** | The screen is pinned. **People can undo that** by holding two buttons or by swiping up and holding. After each start Android may ask to confirm it. | Install the app on any tablet, or use USB on a tablet that already has an account |

Use the weak lock only for a trial or with staff nearby.

## Just try it, without a computer

This is safe on a tablet you also use yourself: nothing is erased, and your home screen stays.

1. Open the [download page](https://github.com/ptrkhh/kiosk-browser/releases) in the tablet's browser,
   download `kiosk-android.apk` and open it. Android asks whether the browser may install apps.
2. Open **Kiosk**. It shows its settings. Type the address of your site over the example. To have a
   staff exit, remove the `;` in front of `pin = 4291` and choose your own digits. All settings are on
   the [project page](https://github.com/ptrkhh/kiosk-browser#settings).
3. Touch **Start**, and **Got it** when Android asks to pin the screen. Android may also explain the
   full screen once; touch **Got it** there too.

To leave, use the staff exit, or undo the pinning. To change the settings, open Android's settings for
the app **Kiosk** and delete its storage; it then asks again. If your site needs the camera, the
microphone, the location or (on Android 17) a server in your own network, allow that there too. To
get rid of the kiosk, uninstall it.

**Do not use the QR code on such a tablet:** it needs a factory reset, which erases everything. The
USB script makes the kiosk the home screen, and locks the tablet completely if it has no account.

Google plans stricter rules in 2027 for apps that do not come from a store. Android will then first
want a [one-time set-up with a day of waiting](https://developer.android.com/developer-verification).
USB is not affected.

## Prepare your settings

For the other ways, unpack `kiosk-android-setup.zip` from the
[download page](https://github.com/ptrkhh/kiosk-browser/releases). Its folder `my-settings` is for
your settings: change `kiosk.ini` in it, the
[project page](https://github.com/ptrkhh/kiosk-browser#settings) explains how.

## Full lock with USB

This is the recommended way. On a computer, put two more things into the unpacked folder:

- `kiosk-android.apk`
- `adb`, unless your computer already has it: download Google's
  [platform-tools](https://developer.android.com/tools/releases/platform-tools) and unpack them there,
  so that there is a folder `platform-tools`

In `my-settings/kiosk.ini` switch `pin` on: without a PIN only a factory reset opens the tablet.

1. Reset the tablet to factory settings. In the first set-up connect to the Wi-Fi, but **skip adding
   an account**, and do not set a screen lock.
2. Open **Settings > About tablet**, touch **Build number** seven times, then turn on **USB
   debugging** under **System > Developer options**.
3. Connect the tablet with USB and allow the computer on the tablet.
4. Run this in the unpacked folder:

   ```bash
   ./setup-usb.sh kiosk-android.apk my-settings                                               # Linux, Mac
   powershell -ExecutionPolicy Bypass -File setup-usb.ps1 kiosk-android.apk my-settings       # Windows
   ```

5. At the end it says which lock the tablet has. Then **turn USB debugging off again** (staff exit,
   settings): whoever can use it can remove the kiosk.

## Full lock with a QR code

**Google may refuse this.** During this set-up a tablet with Google Play only takes apps that
[Google has approved](https://support.google.com/work/android/answer/16694822), and this kiosk is not
one of them. If the tablet says "App blocked to protect your device", reset it and use USB. Try one
tablet before you plan with it.

It works without a cable. The Google key does not fit in the code, so these tablets keep their logs to
themselves unless you add the key with USB later.

1. Open `make-qr.html` in a browser on your computer; `qrcode.js` must stay next to it. Paste your
   `kiosk.ini` with a PIN, type the Wi-Fi, and make the code. **The code contains the Wi-Fi password
   and the PIN.** Do not leave it lying around.
2. Reset the tablet to factory settings. On the first screen touch the same empty spot six times.
   The camera opens.
3. Scan the code. The tablet downloads the app from this project's release page and locks itself.
   Touch **Got it** if Android shows a hint about the full screen.

## Weak lock with USB

Run the USB script on a tablet that already has an account. It says that the lock is weak. Touch
**Got it** when Android asks on the tablet.

## Change settings, videos or the Google key

Change your folder and run the USB script again. It replaces all settings on the tablet with the ones
in the folder; a file that is not in the folder is removed. Without videos of your own the tablet
plays the two that come with the app.

## Update the app

Run the USB script with the new `kiosk-android.apk`. The settings stay the ones in your folder.
Without a cable: staff exit, download the new file with the tablet's browser and open it. The kiosk
comes back by itself with the full lock; otherwise open **Kiosk**.

**From 0.2.0 use the USB script,** and first change `pin_hash` in your `kiosk.ini` to the PIN itself,
such as `pin = 4291`. Without a cable the tablet would show an error page that has no staff exit, and
with the full lock only a factory reset ends that.

## Staff exit

Touch the corner from `kiosk.ini` as often as it says and type the PIN. The normal home screen opens.
The kiosk comes back when you open **Kiosk**, and after a restart of the tablet unless you only
installed the app.

## Logs

```bash
adb shell content read --uri content://io.github.ptrkhh.kiosk.setup/logs > kiosk-logs.jsonl
adb shell content call --uri content://io.github.ptrkhh.kiosk.setup --method state
```

The second command says which lock is on. If your computer does not find `adb`, write
`platform-tools/adb` instead (Windows: `platform-tools\adb`).

## Give a tablet back

```bash
adb shell content call --uri content://io.github.ptrkhh.kiosk.setup --method release
adb uninstall io.github.ptrkhh.kiosk
```

A factory reset does the same.

## Build it yourself

You need Rust, JDK 21, the Android SDK and the NDK version named in `android/app/build.gradle.kts`. The
set-up files are in `android/setup`, the settings in `dist-template`.

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android && ./gradlew :app:assembleRelease
```

An app you build yourself has another signature. A tablet does not take it as an update of the
released one, and the QR page needs its certificate's checksum. GitHub signs the released app with the
key in the repository secrets `KIOSK_KEY_BASE64` and `KIOSK_KEY_PASSWORD`.
