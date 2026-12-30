package io.github.ptrkhh.kiosk

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.media.MediaPlayer
import android.os.CountDownTimer
import android.text.InputType
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.GridLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import java.io.File

/** One of the two videos, over the whole screen and again and again. */
@SuppressLint("ViewConstructor")
class Video(context: Context, private val name: String) : SurfaceView(context), SurfaceHolder.Callback {
    private var player: MediaPlayer? = null

    init {
        holder.addCallback(this)
    }

    private val start = Runnable { play(holder, File(Settings.folder(context), name).takeIf { it.exists() }) }

    override fun surfaceCreated(holder: SurfaceHolder) = start.run()

    /** The owner's video, or the one in the app if there is none or it does not work. */
    private fun play(holder: SurfaceHolder, own: File?) {
        val failed = { reason: String ->
            Core.log("warn", "$name cannot be played ($reason)")
            player?.release()
            player = null
            // Nobody may touch the screen for weeks.
            if (own != null) play(holder, null) else postDelayed(start, 60_000)
        }
        player = MediaPlayer()
        player?.apply {
            setOnErrorListener { _, what, extra ->
                failed("$what, $extra")
                true
            }
            setOnPreparedListener {
                it.isLooping = true
                it.setVideoScalingMode(MediaPlayer.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)
                it.start()
            }
            try {
                setDisplay(holder)
                if (own != null) setDataSource(own.path) else context.assets.openFd(name).use { setDataSource(it) }
                prepareAsync()
            } catch (e: java.io.IOException) {
                failed("$e")
            }
        }
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        removeCallbacks(start)
        player?.release()
        player = null
    }
}

/** The shipped kiosk.ini to change on the tablet itself, when no computer brought one. */
@SuppressLint("ViewConstructor", "SetTextI18n")
class FirstSettings(context: Context, private val saved: () -> Unit) : LinearLayout(context) {
    private val explanation = text("Change the settings of this kiosk, then touch Start.\ngithub.com/ptrkhh/kiosk-browser")
    private val box = EditText(context).apply {
        setText(context.assets.open(Settings.INI).reader().use { it.readText() })
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
        typeface = Typeface.MONOSPACE
        gravity = Gravity.TOP
        setTextColor(Color.WHITE)
        contentDescription = "Settings"
    }

    init {
        orientation = VERTICAL
        setBackgroundColor(Color.BLACK)
        setPadding(64, 64, 64, 64)
        addView(explanation)
        addView(box, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
        addView(Button(context).apply {
            text = "Start"
            setOnClickListener {
                val problem = Settings.save(context, box.text.toString())
                if (problem == null) saved() else explanation.text = problem
            }
        })
    }

    /** What people type first replaces the example. */
    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        box.requestFocus()
        val address = "https://example.com/"
        val start = box.text.indexOf(address)
        if (start >= 0) box.setSelection(start, start + address.length)
    }

    private fun text(text: String) = TextView(context).apply {
        this.text = text
        textSize = 18f
        setTextColor(Color.LTGRAY)
    }
}

/** Text on black: not set up yet, or what is wrong with the settings. */
@SuppressLint("ViewConstructor")
class Message(context: Context, text: String) : TextView(context) {
    init {
        this.text = text
        textSize = 18f
        gravity = Gravity.CENTER
        setTextColor(Color.LTGRAY)
        setBackgroundColor(Color.BLACK)
        setPadding(64, 64, 64, 64)
    }
}

/** Asks for the staff PIN. Closes itself when nobody types. */
@SuppressLint("ViewConstructor")
class PinPad(context: Context, private val right: () -> Unit, private val close: () -> Unit) : LinearLayout(context) {
    private var pin = ""
    private val shown = TextView(context).apply {
        textSize = 28f
        gravity = Gravity.CENTER
        setTextColor(Color.WHITE)
        minLines = 2
    }
    private val idle = object : CountDownTimer(30_000, 30_000) {
        override fun onTick(left: Long) = Unit
        override fun onFinish() = close()
    }

    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER
        setBackgroundColor(Color.BLACK)
        isClickable = true // touches do not reach the page below
        addView(shown)
        val size = (72 * resources.displayMetrics.density).toInt()
        val grid = GridLayout(context).apply { columnCount = 3 }
        for (key in listOf("1", "2", "3", "4", "5", "6", "7", "8", "9", "⌫", "0", "OK", "Cancel")) {
            val button = Button(context).apply {
                text = key
                isAllCaps = false
                textSize = 20f
                setOnClickListener { press(key) }
            }
            val place = GridLayout.LayoutParams().apply {
                width = if (key == "Cancel") size * 3 else size
                height = size
                if (key == "Cancel") columnSpec = GridLayout.spec(0, 3)
            }
            grid.addView(button, place)
        }
        addView(grid, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT))
        show("Staff PIN")
        idle.start()
    }

    private fun show(text: String) {
        shown.text = text
    }

    private fun press(key: String) {
        idle.cancel()
        idle.start()
        when (key) {
            "Cancel" -> close()
            "OK" -> check()
            else -> {
                pin = if (key == "⌫") pin.dropLast(1) else pin + key
                show("•".repeat(pin.length))
            }
        }
    }

    private fun check() {
        val answer = JSONObject(Core.verifyPin(pin))
        pin = ""
        when (answer.optString("result")) {
            "Ok" -> right()
            "Blocked" -> {
                val wait = answer.getLong("until") - System.currentTimeMillis() / 1000
                show("Too many wrong PINs.\nTry again in ${maxOf(wait, 1)} seconds.")
            }
            else -> show("Wrong PIN")
        }
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        idle.cancel()
    }
}
