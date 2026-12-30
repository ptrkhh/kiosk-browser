package io.github.ptrkhh.kiosk

import android.annotation.SuppressLint
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.net.http.SslError
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.TextAttribute
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.HttpAuthHandler
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.ServiceWorkerClient
import android.webkit.ServiceWorkerController
import android.webkit.SslErrorHandler
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebViewDatabase
import android.webkit.WebViewRenderProcess
import android.webkit.WebViewRenderProcessClient
import androidx.annotation.RequiresApi
import androidx.webkit.WebStorageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.io.File

/** What the owner's page says back. All on the main thread, but [typed]. */
interface SiteEvents {
    /** The page is on the screen. */
    fun shown()

    /** The start page cannot be shown. */
    fun failed()

    /** The page went somewhere it must not go. */
    fun strayed()

    /** Its process ended; this [Site] cannot be used any more. */
    fun died()

    /** Somebody uses the tablet's keyboard. Any thread. */
    fun typed()
}

/**
 * The tablet's keyboard is an app of its own: touches on it do not reach the kiosk, only the text
 * does. It is asked not to remember what visitors type.
 */
@SuppressLint("ViewConstructor")
private class TypingView(context: Context, private val typed: () -> Unit) : WebView(context) {
    override fun onCreateInputConnection(info: EditorInfo): InputConnection? {
        val page = super.onCreateInputConnection(info) ?: return null
        info.imeOptions = info.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        return Typing(page)
    }

    private inner class Typing(page: InputConnection) : InputConnectionWrapper(page, false) {
        override fun commitText(text: CharSequence?, cursor: Int): Boolean {
            typed()
            return super.commitText(text, cursor)
        }

        override fun setComposingText(text: CharSequence?, cursor: Int): Boolean {
            typed()
            return super.setComposingText(text, cursor)
        }

        @RequiresApi(33)
        override fun commitText(text: CharSequence, cursor: Int, attribute: TextAttribute?): Boolean {
            typed()
            return super.commitText(text, cursor, attribute)
        }

        @RequiresApi(33)
        override fun setComposingText(text: CharSequence, cursor: Int, attribute: TextAttribute?): Boolean {
            typed()
            return super.setComposingText(text, cursor, attribute)
        }

        override fun deleteSurroundingText(before: Int, after: Int): Boolean {
            typed()
            return super.deleteSurroundingText(before, after)
        }

        override fun sendKeyEvent(event: KeyEvent?): Boolean {
            typed()
            return super.sendKeyEvent(event)
        }
    }
}

private fun blocked() = WebResourceResponse("text/plain", "utf-8", 403, "Blocked", emptyMap(), "".byteInputStream())

private fun isBlocked(request: WebResourceRequest) =
    !Core.allowed(request.url.toString(), request.isForMainFrame)

/**
 * The web view with the site. It gets no bridge into the app, and nothing in it opens another app:
 * no downloads, file pickers, menus, dialogs or new windows.
 *
 * shortcut: Android does not show the app where a request inside a page is redirected to, nor
 * WebSockets, so those can reach servers that are not allowed; see "Known limitations".
 */
@SuppressLint("SetJavaScriptEnabled", "ClickableViewAccessibility")
class Site(
    context: Context,
    private val events: SiteEvents,
    private val granted: Map<String, Boolean>,
    zoom: Double,
    clearData: Boolean,
) {
    val view: WebView = TypingView(context, events::typed)
    private var visible = false
    private var hangs = 0

    init {
        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mediaPlaybackRequiresUserGesture = false
            useWideViewPort = true
            loadWithOverviewMode = true
            allowFileAccess = false
            allowContentAccess = false
            setSupportZoom(false)
            setGeolocationEnabled(granted["geolocation"] == true)
        }
        view.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        view.overScrollMode = View.OVER_SCROLL_NEVER
        view.setBackgroundColor(android.graphics.Color.BLACK)
        // A long press would select text, and offer to share it or search for it.
        view.setOnLongClickListener { true }
        view.isHapticFeedbackEnabled = false
        view.webViewClient = Client()
        view.webChromeClient = Chrome()
        view.setWebViewRenderProcessClient(context.mainExecutor, Hangs())
        val scripts = listOfNotNull(
            "if (window === top) document.documentElement.style.zoom = $zoom".takeIf { zoom != 1.0 },
            "delete window.caches; delete Navigator.prototype.serviceWorker".takeIf { clearData && !CLEARS_ALL },
        )
        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            for (script in scripts) WebViewCompat.addDocumentStartJavaScript(view, script, setOf("*"))
        } else if (scripts.isNotEmpty()) {
            Core.log("warn", "Android System WebView is too old for zoom and to delete all of a visitor's data")
        }
    }

    fun open(url: String) = view.loadUrl(url)

    fun close() {
        view.stopLoading()
        view.destroy()
    }

    private inner class Client : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (!isBlocked(request)) return false
            // The start page itself leads elsewhere, so there is nothing to show.
            if (request.isForMainFrame && !visible) events.failed()
            return true
        }

        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
            if (!isBlocked(request)) return null
            // A form that was sent to another server: Android does not ask before those.
            if (request.isForMainFrame) view.post { events.strayed() }
            return blocked()
        }

        override fun onPageStarted(view: WebView, url: String, icon: Bitmap?) {
            if (url.startsWith("http") && !Core.allowed(url, true)) events.strayed()
        }

        /** The page has arrived. Unlike the next one this also comes while the screen is off. */
        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) = Core.event("shown")

        override fun onPageCommitVisible(view: WebView, url: String) {
            visible = true
            // As in every browser. Black until now, so that nothing flashes between two pages.
            view.setBackgroundColor(android.graphics.Color.WHITE)
            events.shown()
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (request.isForMainFrame) fail("${error.description}")
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, answer: WebResourceResponse) {
            if (request.isForMainFrame && answer.statusCode >= 500) fail("HTTP ${answer.statusCode}")
        }

        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            if (error.url == view.url || !visible) fail("certificate: problem ${error.primaryError}")
        }

        override fun onReceivedHttpAuthRequest(view: WebView, handler: HttpAuthHandler, host: String, realm: String) {
            handler.cancel()
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            Core.log("crash", if (hangs > 0) "hung" else if (detail.didCrash()) "crashed" else "out of memory")
            events.died()
            return true
        }

        private fun fail(reason: String) {
            Core.log("error", reason)
            events.failed()
        }
    }

    private inner class Hangs : WebViewRenderProcessClient() {
        // Called every 5 seconds or so. A slow page may need some time.
        override fun onRenderProcessUnresponsive(view: WebView, process: WebViewRenderProcess?) {
            hangs += 1
            if (hangs >= 3) process?.terminate()
        }

        override fun onRenderProcessResponsive(view: WebView, process: WebViewRenderProcess?) {
            hangs = 0
        }
    }

    private inner class Chrome : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) {
            val allowed = request.resources.filter {
                when (it) {
                    PermissionRequest.RESOURCE_VIDEO_CAPTURE -> granted["camera"] == true
                    PermissionRequest.RESOURCE_AUDIO_CAPTURE -> granted["microphone"] == true
                    else -> false
                }
            }
            if (allowed.isEmpty()) request.deny() else request.grant(allowed.toTypedArray())
        }

        override fun onGeolocationPermissionsShowPrompt(origin: String, callback: GeolocationPermissions.Callback) {
            callback.invoke(origin, granted["geolocation"] == true, false)
        }

        // As on the desktop: no boxes over the kiosk that only staff could close.
        override fun onJsAlert(view: WebView, url: String, message: String, result: JsResult) = cancel(result)
        override fun onJsConfirm(view: WebView, url: String, message: String, result: JsResult) = cancel(result)
        override fun onJsPrompt(
            view: WebView, url: String, message: String, value: String?, result: JsPromptResult,
        ) = cancel(result)

        override fun onJsBeforeUnload(view: WebView, url: String, message: String, result: JsResult): Boolean {
            result.confirm()
            return true
        }

        override fun onShowFileChooser(
            view: WebView, callback: ValueCallback<Array<android.net.Uri>>, parameters: FileChooserParams,
        ): Boolean {
            callback.onReceiveValue(null)
            return true
        }

        private fun cancel(result: JsResult): Boolean {
            result.cancel()
            return true
        }
    }

    companion object {
        /**
         * Older web views do not delete the files that a page's scripts keep (cache storage and
         * service workers). With `clear_data_on_reset` the page cannot keep any there.
         */
        private val CLEARS_ALL = WebViewFeature.isFeatureSupported(WebViewFeature.DELETE_BROWSING_DATA)

        private var started = false

        /** Before the first web view. Again in the same process it only sets the same rules. */
        fun start(context: Context, clearData: Boolean) {
            // Killed within half a minute of a visitor's first step, an old web view does not know
            // any more what it has to delete. The folder itself must stay: Android has just made it.
            if (clearData && !started) File(context.dataDir, "app_webview").listFiles()?.forEach { it.deleteRecursively() }
            started = true
            // Requests of service workers do not go through a web view.
            val none = clearData && !CLEARS_ALL
            ServiceWorkerController.getInstance().setServiceWorkerClient(object : ServiceWorkerClient() {
                override fun shouldInterceptRequest(request: WebResourceRequest) =
                    if (!none && Core.allowed(request.url.toString(), false)) null else blocked()
            })
        }

        /** Deletes everything the last visitor left behind. All [Site]s must be closed. */
        fun clear(context: Context, done: () -> Unit) {
            WebViewDatabase.getInstance(context).clearHttpAuthUsernamePassword()
            GeolocationPermissions.getInstance().clearAll()
            context.getSystemService(ClipboardManager::class.java).clearPrimaryClip()
            val storage = WebStorage.getInstance()
            if (CLEARS_ALL) {
                WebStorageCompat.deleteBrowsingData(storage, context.mainExecutor) { done() }
                return
            }
            storage.deleteAllData()
            WebView(context).apply { clearCache(true) }.destroy()
            CookieManager.getInstance().removeAllCookies {
                CookieManager.getInstance().flush()
                done()
            }
        }
    }
}
