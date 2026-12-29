package io.github.ptrkhh.kiosk

import android.content.Context
import android.os.PersistableBundle
import java.io.File

/** The kiosk's files, all private to the app. */
object Settings {
    const val INI = "kiosk.ini"
    const val JSON = "kiosk-config.json"
    val names = setOf(INI, JSON, "kiosk-credential.json", "kiosk-offline.mp4", "kiosk-screensaver.mp4")

    fun folder(context: Context) = File(context.filesDir, "settings").apply { mkdirs() }
    fun data(context: Context) = File(context.filesDir, "data").apply { mkdirs() }
    fun exist(context: Context) = File(folder(context), INI).exists()

    /** This start or end is no crash; see `crash_loop` in crates/kiosk-android. */
    fun forgetStarts(context: Context) = File(data(context), "starts.json").delete()

    /** From the QR code: the text of both files. */
    fun save(context: Context, extras: PersistableBundle?) {
        for (name in listOf(INI, JSON)) {
            extras?.getString(name)?.let { File(folder(context), name).writeText(it) }
        }
    }
}
