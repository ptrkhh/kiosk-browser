package io.github.ptrkhh.kiosk

import android.content.Context
import android.os.PersistableBundle
import java.io.File

/** The kiosk's files, all private to the app. */
object Settings {
    const val INI = "kiosk.ini"
    val names = setOf(INI, "kiosk-credential.json", "kiosk-offline.mp4", "kiosk-screensaver.mp4")

    fun folder(context: Context) = File(context.filesDir, "settings").apply { mkdirs() }
    fun data(context: Context) = File(context.filesDir, "data").apply { mkdirs() }
    fun exist(context: Context) = File(folder(context), INI).exists()

    /** What people typed on the tablet. Not saved if something is wrong with it: then that is the answer. */
    fun save(context: Context, ini: String): String? {
        val new = File(folder(context), "new.ini").apply { writeText(ini) }
        val problem = Core.problem(new.path)
        if (problem.isNotEmpty()) return problem
        new.renameTo(File(folder(context), INI))
        return null
    }

    /** This start or end is no crash; see `crash_loop` in crates/kiosk-android. */
    fun forgetStarts(context: Context) = File(data(context), "starts.json").delete()

    /** From the QR code: the text of [INI]. */
    fun save(context: Context, extras: PersistableBundle?) {
        extras?.getString(INI)?.let { File(folder(context), INI).writeText(it) }
    }
}
