package io.github.ptrkhh.kiosk

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.provider.Settings.Secure
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.window.OnBackInvokedDispatcher
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.json.JSONObject
import kotlin.concurrent.thread

/** How often a tablet without the full lock may ask to pin the screen. */
private const val ASK_AGAIN_MS = 60_000L

/** The kiosk. One activity is one process: when it goes, everything starts afresh. */
class MainActivity : Activity(), SiteEvents {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var root: FrameLayout
    private lateinit var view: JSONObject
    private var running = false
    private var home = ""
    private var site: Site? = null
    private var cover: View? = null // over the site: a video or a message
    private var showing = ""
    private var pad: PinPad? = null
    private var diedAt = -ASK_AGAIN_MS
    private var askedAt = -ASK_AGAIN_MS

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (Lock.hasExited(this)) {
            Lock.off(this)
            Lock.openTablet(this)
            finish()
            return
        }
        root = FrameLayout(this)
        setContentView(root)
        fullScreen()
        ignoreBack()
        if (!Settings.exist(this)) {
            // Set up with USB or a QR code, the kiosk must not ask visitors for new settings, even if
            // they got out of the weak lock and deleted the old ones.
            val own = !Lock.isOwner(this) && !Lock.isHome(this)
            cover(if (own) FirstSettings(this, ::begin) else Message(this,
                "This tablet is not set up yet.\n\ngithub.com/ptrkhh/kiosk-browser/tree/main/android"))
            return
        }
        begin()
    }

    private fun begin() {
        cover(null)
        Lock.prepare(this)
        if (Lock.isFirstStart(this)) {
            Settings.forgetStarts(this)
            // Not after the first settings: Android would refuse to pin the page behind the curtain.
            if (!hasWindowFocus()) startActivity(Intent(this, CurtainActivity::class.java))
        }
        Thread.setDefaultUncaughtExceptionHandler { _, error ->
            Core.log("panic", error.stackTraceToString())
            Core.stop()
            restart(this)
        }
        start()
        keepLocked.run()
    }

    @SuppressLint("HardwareIds")
    private fun start() {
        val device = Secure.getString(contentResolver, Secure.ANDROID_ID) ?: "tablet"
        val screen = Core.Screen { name, url -> main.post { command(name, url) } }
        view = JSONObject(Core.start(Settings.folder(this).path, Settings.data(this).path, device, screen))
        running = true
        if (view.getBoolean("keep_awake")) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val allowed = view.getJSONObject("permissions")
        val permissions = mapOf(
            "camera" to Manifest.permission.CAMERA,
            "microphone" to Manifest.permission.RECORD_AUDIO,
            "geolocation" to Manifest.permission.ACCESS_FINE_LOCATION,
        ).filterKeys(allowed::getBoolean)
        Lock.grant(this, permissions.values + Lock.localNetwork)
        for ((name, permission) in permissions) {
            if (!Lock.has(this, permission)) Core.log("warn", "Android does not let the app use: $name")
        }
        registerReceiver(sleep, IntentFilter(Intent.ACTION_SCREEN_OFF).apply { addAction(Intent.ACTION_SCREEN_ON) })
        if (view.isNull("error")) {
            Site.start(this, view.getBoolean("clear_data"))
        } else {
            val device = view.getString("device_id")
            cover(Message(this, "Kiosk safe mode\n\ndevice: $device\n\n${view.getString("error")}"))
        }
    }

    private val sleep = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) =
            Core.event(if (intent.action == Intent.ACTION_SCREEN_OFF) "slept" else "woke")
    }

    private fun command(name: String, url: String) {
        showing = name
        when (name) {
            "site" -> {
                home = url
                open()
            }
            "offline", "screensaver" -> {
                close()
                cover(Video(this, "kiosk-$name.mp4"))
            }
            "blank" -> {
                close()
                cover(View(this))
            }
            "clear" -> clear()
            "restart" -> {
                Core.stop()
                restart(this)
            }
        }
    }

    /** What covers the site stays until the page is on the screen. */
    private fun open() {
        val allowed = view.getJSONObject("permissions")
        val granted = allowed.keys().asSequence().associateWith { allowed.optBoolean(it) }
        val site = site ?: Site(this, this, granted, view.getDouble("zoom"), view.getBoolean("clear_data")).also {
            root.addView(it.view, 0)
            site = it
        }
        site.open(home)
    }

    private fun close() {
        site?.let {
            root.removeView(it.view)
            it.close()
        }
        site = null
    }

    private fun cover(view: View?) {
        cover?.let(root::removeView)
        cover = view
        view?.let { root.addView(it, if (site == null) 0 else 1) }
    }

    private fun clear() {
        var done = false
        val finish = {
            if (!done) {
                done = true
                Core.event("cleared")
            }
        }
        // Without an answer the screen would stay black forever.
        main.postDelayed({
            if (!done) Core.log("warn", "Android did not say that the last visitor's data is deleted")
            finish()
        }, 10_000)
        Site.clear(this, finish)
    }

    override fun shown() {
        if (showing != "site") return
        cover(null)
        Core.event("shown")
    }

    override fun failed() = Core.event("failed")

    override fun typed() = active()

    override fun strayed() {
        if (showing == "site") open()
    }

    override fun died() {
        close()
        cover(View(this))
        val now = SystemClock.elapsedRealtime()
        val again = now - diedAt < 60_000
        diedAt = now
        if (showing != "site") return
        // A page that dies at once would do it again.
        if (again) failed() else open()
    }

    // --- the staff exit ---

    private fun askPin() {
        if (pad != null) return
        pad = PinPad(this, ::exit, ::closePad).also(root::addView)
    }

    private fun closePad() {
        pad?.let(root::removeView)
        pad = null
    }

    private fun exit() {
        main.removeCallbacksAndMessages(null)
        running = false // or the lock comes back
        Core.stop()
        Settings.forgetStarts(this)
        Lock.setExited(this, true)
        // On a slow tablet the rest can take seconds, and once on Android 14 it did not happen at
        // all. The next process opens the tablet, too.
        thread {
            Thread.sleep(1000)
            Process.killProcess(Process.myPid())
        }
        Lock.off(this)
        Lock.openTablet(this)
        finishAndRemoveTask()
    }

    override fun onDestroy() {
        super.onDestroy()
        if (::root.isInitialized) Process.killProcess(Process.myPid())
    }

    // --- the lock ---

    private val keepLocked = object : Runnable {
        override fun run() {
            main.removeCallbacks(this)
            val now = SystemClock.elapsedRealtime()
            val full = Lock.isOwner(this@MainActivity)
            val mayAsk = full || now - askedAt >= ASK_AGAIN_MS
            if (hasWindowFocus() && !Lock.isOn(this@MainActivity) && mayAsk) {
                askedAt = now
                Lock.on(this@MainActivity)
            }
            main.postDelayed(this, if (full && !Lock.isOn(this@MainActivity)) 1000 else ASK_AGAIN_MS)
        }
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (!focused || !::root.isInitialized) return
        fullScreen()
        if (running) keepLocked.run()
    }

    private fun fullScreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, root).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        // The tablet's keyboard must not cover the field.
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            view.setPadding(0, 0, 0, insets.getInsets(WindowInsetsCompat.Type.ime()).bottom)
            WindowInsetsCompat.CONSUMED
        }
    }

    private fun ignoreBack() {
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) {}
        }
    }

    @SuppressLint("GestureBackNavigation") // newer Android: see ignoreBack
    @Deprecated("Android 12 and older")
    override fun onBackPressed() = Unit

    // --- input: the staff's taps, the idle time and the end of the screen saver ---

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (running && event.actionMasked == MotionEvent.ACTION_DOWN) {
            val (width, height) = root.width.toDouble() to root.height.toDouble()
            if (Core.tap(event.x.toDouble(), event.y.toDouble(), width, height)) askPin()
        }
        if (pad == null && showing == "screensaver") {
            if (event.actionMasked == MotionEvent.ACTION_UP) Core.event("touched")
            return true
        }
        return super.dispatchTouchEvent(event)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        active()
        if (pad == null && showing == "screensaver") {
            if (event.action == KeyEvent.ACTION_UP) Core.event("touched")
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        active()
        return super.dispatchGenericMotionEvent(event)
    }

    /** Somebody is there: a tap outside of every corner. */
    private fun active() {
        if (running) Core.tap(-1.0, -1.0, 1.0, 1.0)
    }

    companion object {
        /**
         * As the home screen, if the app is that. For Android the home screen and an app are never
         * the same, so otherwise the next press of "home" would open a second kiosk.
         */
        fun open(context: Context) {
            val intent = if (Lock.isHome(context)) {
                Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
            } else {
                Intent(context, MainActivity::class.java)
            }
            context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }

        /** Ends this process; Android opens the app again in a new one. */
        fun restart(context: Context) {
            open(context)
            Process.killProcess(Process.myPid())
        }
    }
}

/**
 * A black page over the kiosk, for a moment after every start of the tablet. When Android's System UI
 * hangs during the start, Android 15 and 16 never show the home screen, so the kiosk stays black. It
 * shows it again when another app was in front. (Seen on slow tablets.)
 */
class CurtainActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        Handler(Looper.getMainLooper()).postDelayed(::finish, 10_000)
    }

    /** From here on the kiosk behind it counts as hidden. */
    override fun onEnterAnimationComplete() = finish()
}
