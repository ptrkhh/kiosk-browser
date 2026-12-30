package io.github.ptrkhh.kiosk

/** The shared Rust code (crates/kiosk-android). [start] comes before all but [problem], once per process. */
object Core {
    init {
        System.loadLibrary("kiosk_android")
    }

    fun interface Screen {
        /** `site` with its address, `offline`, `screensaver`, `blank`, `clear` or `restart`. Any thread. */
        fun command(name: String, url: String)
    }

    external fun start(settings: String, data: String, deviceId: String, screen: Screen): String
    /** What is wrong with the settings in this file; empty: nothing. */
    external fun problem(ini: String): String
    external fun event(name: String)
    external fun allowed(url: String, mainFrame: Boolean): Boolean
    external fun tap(x: Double, y: Double, width: Double, height: Double): Boolean
    external fun verifyPin(pin: String): String
    external fun log(kind: String, detail: String)
    external fun stop()
}
