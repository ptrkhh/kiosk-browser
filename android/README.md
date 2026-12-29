# Android tablets

For tablets with Android 10 or newer. The app is `kiosk-android.apk`. It uses the tablet's own web
view, so keep **Android System WebView** (or Chrome) up to date.

| Lock | What it does | How you get it |
|---|---|---|
| **Full** | Home, back, notifications, other apps and safe mode are blocked. The kiosk starts with the tablet. | An empty tablet, set up with USB or a QR code |
| **Weak** | The screen is pinned. **People can undo that** by holding two buttons or by swiping up and holding. After each start Android may ask to confirm it. | A tablet that already has an account |

Use the weak lock only for a trial or with staff nearby.

Unpack `kiosk-android-setup.zip` from the
[download page](https://github.com/ptrkhh/kiosk-browser/releases). Its folder `my-settings` is for
your settings: change `kiosk.ini` in it, the
[project page](https://github.com/ptrkhh/kiosk-browser#settings) explains how. For the staff exit you
need a PIN hash: `kioskctl hash-pin 4291`; `kioskctl` is in the Windows zip and in the Ubuntu package
(`/usr/lib/kiosk/kioskctl`).

## Full lock with USB

You need a computer with [`adb`](https://developer.android.com/tools/releases/platform-tools), and
`kiosk-android.apk` in the unpacked folder.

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

5. The last line says which lock the tablet has. Then **turn USB debugging off again** (staff exit,
   settings): whoever can use it can remove the kiosk.

## Full lock with a QR code

Good for many tablets, without a cable. The Google key does not fit in the code, so these tablets
keep their logs to themselves unless you add the key with USB later.

1. Open `make-qr.html` in a browser on your computer; `qrcode.js` must stay next to it. Paste your
   `kiosk.ini`, type the Wi-Fi, and make the code. **The code contains the Wi-Fi password.** Do not
   leave it lying around.
2. Reset the tablet to factory settings. On the first screen touch the same empty spot six times.
   The camera opens.
3. Scan the code. The tablet downloads the app from this project's release page and locks itself.
   Touch **Got it** if Android shows a hint about the full screen.

## Weak lock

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

## Staff exit

Touch the corner from `kiosk.ini` as often as it says and type the PIN. The normal home screen opens.
The kiosk comes back when you open **Kiosk** or restart the tablet.

## Logs

```bash
adb shell content read --uri content://io.github.ptrkhh.kiosk.setup/logs > kiosk-logs.jsonl
adb shell content call --uri content://io.github.ptrkhh.kiosk.setup --method state
```

The second command says which lock is on.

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
released one, and the QR page needs its certificate's checksum.
