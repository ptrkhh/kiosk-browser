package io.github.ptrkhh.kiosk

import android.app.Activity
import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.BroadcastReceiver
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.os.Process
import java.io.File
import java.io.FileNotFoundException

private const val EXTRAS = DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE

@Suppress("DEPRECATION") // the new form needs Android 13
private fun extras(intent: Intent): PersistableBundle? = intent.getParcelableExtra(EXTRAS)

/** The app's icon. */
class OpenActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        Lock.setExited(this, false)
        if (Settings.exist(this)) Lock.prepare(this)
        MainActivity.open(this)
        finish()
    }
}

/** The full lock. It also gets the settings from a QR code if Android does not ask [ProvisioningActivity]. */
class AdminReceiver : DeviceAdminReceiver() {
    override fun onProfileProvisioningComplete(context: Context, intent: Intent) {
        Settings.save(context, extras(intent))
        Lock.prepare(context)
        MainActivity.open(context)
    }
}

/** Android's questions during the set-up with a QR code. */
class ProvisioningActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val answer = Intent()
        if (intent.action == DevicePolicyManager.ACTION_GET_PROVISIONING_MODE) {
            answer.putExtra(
                DevicePolicyManager.EXTRA_PROVISIONING_MODE,
                DevicePolicyManager.PROVISIONING_MODE_FULLY_MANAGED_DEVICE,
            )
            answer.putExtra(DevicePolicyManager.EXTRA_PROVISIONING_SKIP_EDUCATION_SCREENS, true)
        } else {
            Settings.save(this, extras(intent))
            Lock.prepare(this)
        }
        setResult(RESULT_OK, answer)
        finish()
    }
}

/** After an update the kiosk comes back by itself, if Android lets it. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Lock.setExited(context, false)
        if (!Settings.exist(context)) return
        Lock.prepare(context)
        MainActivity.open(context)
    }
}

/**
 * The door for the USB set-up, open only to `adb shell` (permission DUMP):
 *
 *     content write --uri content://io.github.ptrkhh.kiosk.setup/kiosk.ini < kiosk.ini
 *     content delete --uri content://io.github.ptrkhh.kiosk.setup/kiosk-credential.json
 *     content read --uri content://io.github.ptrkhh.kiosk.setup/logs
 *     content call --uri content://io.github.ptrkhh.kiosk.setup --method stop    (or: home, release, state)
 */
class SetupProvider : ContentProvider() {
    override fun onCreate() = true

    private fun file(uri: Uri): File {
        val name = uri.lastPathSegment
        if (name !in Settings.names) throw FileNotFoundException("one of ${Settings.names} or logs")
        return File(Settings.folder(context!!), name!!)
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (uri.lastPathSegment == "logs" && mode == "r") {
            return openPipeHelper(uri, "text/plain", null, null) { output, _, _, _, _ ->
                ParcelFileDescriptor.AutoCloseOutputStream(output).use { stream ->
                    Settings.data(context!!).walk().filter { it.extension == "jsonl" }
                        .sortedBy { it.lastModified() }.forEach { file -> file.inputStream().use { it.copyTo(stream) } }
                }
            }
        }
        // The settings can be read back, the Google key cannot.
        if (mode == "r" && uri.lastPathSegment == Settings.INI) {
            return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY)
        }
        if (!mode.startsWith("w")) throw FileNotFoundException("write only")
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.parseMode("wt"))
    }

    override fun delete(uri: Uri, selection: String?, arguments: Array<String>?) =
        if (file(uri).delete()) 1 else 0

    override fun call(method: String, argument: String?, extras: Bundle?): Bundle {
        val context = context!!
        // Android checks the provider's permission for everything but this.
        context.enforceCallingPermission(android.Manifest.permission.DUMP, "only adb")
        when (method) {
            "stop" -> {
                Lock.setExited(context, false)
                Settings.forgetStarts(context)
                Handler(Looper.getMainLooper()).postDelayed({ Process.killProcess(Process.myPid()) }, 300)
            }
            "home" -> Lock.offerHome(context)
            "release" -> Lock.release(context)
        }
        return Bundle().apply {
            putString("lock", if (Lock.isOwner(context)) "full" else "weak")
            putBoolean("locked", Lock.isOn(context))
        }
    }

    override fun query(u: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?) = null
    override fun getType(uri: Uri) = null
    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun update(uri: Uri, values: ContentValues?, s: String?, a: Array<String>?) = 0
}
