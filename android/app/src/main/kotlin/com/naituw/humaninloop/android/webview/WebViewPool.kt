package com.naituw.humaninloop.android.webview

import android.annotation.SuppressLint
import android.content.ComponentCallbacks2
import android.content.Context
import android.content.MutableContextWrapper
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.view.ActionMode
import android.view.Choreographer
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.webkit.WebView
import androidx.annotation.MainThread
import kotlin.math.abs

/** UI-thread pool. Call prewarm from the foreground UI, never from a push wakeup. */
@MainThread
object WebViewPool : ComponentCallbacks2 {
    private var application: Context? = null
    private var idle: MarkdownPage? = null
    private var resetting: MarkdownPage? = null
    private val active = mutableSetOf<MarkdownPage>()
    private var nextLease = 0L
    private var lastNightMode: Int = Configuration.UI_MODE_NIGHT_UNDEFINED

    fun prewarm(context: Context) {
        if (idle != null || resetting != null || !supportsWebBridge()) return
        // Use the foreground display for construction without retaining the Activity in the pool.
        val wrapper = MutableContextWrapper(context)
        val page = create(wrapper)
        page.prewarm(context.resources.displayMetrics.widthPixels)
        idle = page
        wrapper.baseContext = context.applicationContext
    }

    private fun create(context: MutableContextWrapper): MarkdownPage {
        if (application == null) {
            lastNightMode = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
            application = context.applicationContext.also { it.registerComponentCallbacks(this) }
        }
        return MarkdownPage(context) { page ->
            if (page !in active) {
                if (idle === page) idle = null
                if (resetting === page) resetting = null
                page.dispose()
            }
        }
    }

    internal fun acquire(context: Context): MarkdownPage? {
        if (active.size >= 8) return null
        val page = idle ?: create(MutableContextWrapper(context))
        idle = null
        active.add(page)
        page.attach(context, ++nextLease)
        return page
    }

    internal fun release(page: MarkdownPage) {
        if (!active.remove(page)) return
        page.unbind()
        if (!page.ready || page.failed || idle != null || resetting != null) {
            page.dispose()
            return
        }
        resetting = page
        page.evaluateJavascript("AHFind.stop(); AHHost.bind(0, 0); AH.reset()") { result ->
            if (resetting !== page) return@evaluateJavascript
            resetting = null
            if (result == "1") idle = page else page.dispose()
        }
    }

    private fun purgeIdle() {
        idle?.dispose()
        idle = null
        resetting?.dispose()
        resetting = null
    }

    fun shutdown() {
        purgeIdle()
        active.toList().forEach { page ->
            page.fail()
            page.unbind()
            page.dispose()
        }
        active.clear()
        application?.unregisterComponentCallbacks(this)
        application = null
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        val nightMode = newConfig.uiMode and Configuration.UI_MODE_NIGHT_MASK
        if (nightMode != lastNightMode) {
            lastNightMode = nightMode
            // Drop any idle WebView cached under the previous light/dark theme.
            purgeIdle()
        }
    }

    @Suppress("DEPRECATION")
    override fun onTrimMemory(level: Int) {
        when {
            level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL ||
                level >= ComponentCallbacks2.TRIM_MEMORY_COMPLETE -> shutdown()
            level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> purgeIdle()
        }
    }

    @Deprecated("Use onTrimMemory")
    override fun onLowMemory() = shutdown()
}

@SuppressLint("ViewConstructor")
internal open class AnnotatingWebView(context: Context) : WebView(context) {
    var annotate: (() -> Unit)? = null

    override fun startActionMode(callback: ActionMode.Callback): ActionMode? =
        startActionMode(callback, ActionMode.TYPE_PRIMARY)

    override fun startActionMode(callback: ActionMode.Callback, type: Int): ActionMode? {
        if (annotate == null) return super.startActionMode(callback, type)
        val title = if (resources.configuration.locales[0].language == "zh") "添加附注" else "Add Annotation"
        return super.startActionMode(object : ActionMode.Callback2() {
            private fun addItem(menu: Menu) {
                if (menu.findItem(ANNOTATE_ID) == null) {
                    menu.add(Menu.NONE, ANNOTATE_ID, Menu.NONE, title)
                        .setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM)
                }
            }

            override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
                if (!callback.onCreateActionMode(mode, menu)) return false
                addItem(menu)
                return true
            }

            override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
                val changed = callback.onPrepareActionMode(mode, menu)
                addItem(menu)
                return changed
            }

            override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
                if (item.itemId != ANNOTATE_ID) return callback.onActionItemClicked(mode, item)
                annotate?.invoke()
                mode.finish()
                return true
            }

            override fun onGetContentRect(mode: ActionMode, view: View, outRect: Rect) {
                if (callback is ActionMode.Callback2) callback.onGetContentRect(mode, view, outRect)
                else super.onGetContentRect(mode, view, outRect)
            }

            override fun onDestroyActionMode(mode: ActionMode) = callback.onDestroyActionMode(mode)
        }, type)
    }

    fun dispose() {
        (parent as? ViewGroup)?.removeView(this)
        destroy()
    }

    private companion object {
        const val ANNOTATE_ID = 0x00a1107e
    }
}

@SuppressLint("ViewConstructor")
internal class MarkdownPage(
    private val wrapper: MutableContextWrapper,
    private val onBroken: (MarkdownPage) -> Unit,
) : AnnotatingWebView(wrapper) {
    private val client = WebMarkdownClient(wrapper.applicationContext, onFailure = ::fail)
    // A prewarmed or newly checked out page may not yet have a View handler.
    private val handlerForTimeout = Handler(Looper.getMainLooper())
    private val watchdog = Runnable { fail() }
    private val bridge = AndroidWebBridge(this, client, ::didLoad, ::reportHeight, ::fail)
    private var lease = 0L
    private var revision = 0L
    private var input: MarkdownInput? = null
    private var drawn: MarkdownInput? = null
    private var finder: PageFindController? = null
    private var viewport = ImageViewport()
    private var awaitingLayout = false
    private var urlLoaded = false
    private var settled = false
    private var visualRequestId = 0L
    private var onHeight: ((Int, Boolean) -> Unit)? = null
    private var onFailure: (() -> Unit)? = null
    private val slop = ViewConfiguration.get(wrapper).scaledTouchSlop
    private var downX = 0f
    private var downY = 0f

    var failed = false
        private set
    var ready = false
        private set

    init {
        layoutParams = matchParentParams()
        configureOffline(client)
        setBackgroundColor(Color.TRANSPARENT)
        isVerticalScrollBarEnabled = false
        isHorizontalScrollBarEnabled = false
        overScrollMode = OVER_SCROLL_NEVER
        addOnLayoutChangeListener { _, left, _, right, _, _, _, _, _ ->
            // A pooled page can still have the preceding lease's width until this layout.
            if (awaitingLayout && right > left) {
                awaitingLayout = false
                if (ready) drawIfNeeded()
                else if (!urlLoaded) {
                    urlLoaded = true
                    loadUrl(APP_BASE_URL)
                }
            }
        }
    }

    /** Loads the static Markdown shell at the display width before any request is opened. */
    fun prewarm(widthPx: Int) {
        if (urlLoaded || failed) return
        val width = widthPx.coerceAtLeast(1)
        measure(
            MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(1, MeasureSpec.EXACTLY),
        )
        layout(0, 0, width, 1)
        urlLoaded = true
        loadUrl(APP_BASE_URL)
    }

    private fun matchParentParams() = ViewGroup.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT,
    )

    fun attach(context: Context, leaseId: Long) {
        wrapper.baseContext = context
        layoutParams = matchParentParams()
        lease = leaseId
        awaitingLayout = true
        settled = false
        handlerForTimeout.postDelayed(watchdog, 6_000)
    }

    fun unbind() {
        handlerForTimeout.removeCallbacks(watchdog)
        (parent as? ViewGroup)?.removeView(this)
        finder?.detach(this)
        finder = null
        input = null
        drawn = null
        lease = 0
        onHeight = null
        onFailure = null
        annotate = null
        bridge.bind(null)
        wrapper.baseContext = wrapper.applicationContext
    }

    fun fail() {
        if (failed) return
        failed = true
        handlerForTimeout.removeCallbacks(watchdog)
        onFailure?.invoke()
        onBroken(this)
    }

    private fun didLoad() {
        ready = true
        drawIfNeeded()
    }

    private fun reportHeight(height: Int, rendered: Boolean) {
        val clamped = height.coerceIn(1, 20_000)
        if (!rendered || settled) {
            onHeight?.invoke(clamped, rendered && settled)
            return
        }
        // Apply the final height while still transparent, then wait for Chromium to rasterize the resized surface.
        onHeight?.invoke(clamped, false)
        val activeLease = lease
        val activeRev = revision
        val requestId = ++visualRequestId
        fun finishSettle() {
            if (lease != activeLease || revision != activeRev || failed || settled) return
            handlerForTimeout.removeCallbacks(watchdog)
            settled = true
            onHeight?.invoke(clamped, true)
            bridge.callbacks.onSettled()
        }
        // Wait one Choreographer frame so Compose applies the resized height to this WebView before requesting a visual commit.
        Choreographer.getInstance().postFrameCallback {
            post {
                if (lease != activeLease || revision != activeRev || failed || settled) return@post
                if (isAttachedToWindow) {
                    postVisualStateCallback(requestId, object : VisualStateCallback() {
                        override fun onComplete(id: Long) {
                            if (id == requestId) finishSettle()
                        }
                    })
                } else {
                    finishSettle()
                }
            }
        }
    }

    fun update(
        next: MarkdownInput,
        notes: MarkdownAnnotations,
        visible: ImageViewport,
        controller: PageFindController?,
        callbacks: WebMarkdownCallbacks,
        height: (height: Int, settled: Boolean) -> Unit,
        fallback: () -> Unit,
    ) {
        onHeight = height
        onFailure = fallback
        if (finder !== controller) {
            finder?.detach(this)
            if (ready) evaluateJavascript("AHFind.stop()", null)
            finder = controller
        }
        val oldNotes = bridge.annotations
        val oldViewport = viewport
        bridge.callbacks = callbacks
        bridge.annotations = notes
        bridge.options = next.options
        annotate = if (notes.enabled || notes.allowsHtmlAnnotations) bridge::annotate else null
        input = next
        viewport = visible
        applyWebDarkMode(next.dark)
        if (ready && drawn == next) {
            if (oldViewport != visible) evaluateJavascript("AH.imageViewport(${visible.top}, ${visible.bottom})", null)
            if (oldNotes != notes) evaluateJavascript(notes.updateScript(oldNotes), null)
            attachFinder()
        } else {
            drawIfNeeded()
        }
    }

    private fun drawIfNeeded() {
        val next = input ?: return
        if (!ready || awaitingLayout || next.width <= 0 || failed) return
        drawn = next
        val render = RenderId(lease, ++revision)
        bridge.bind(render)
        evaluateJavascript(next.renderScript(render, viewport, bridge.annotations)) { result ->
            if (lease == render.lease && revision == render.rev && result != "1") fail()
        }
        attachFinder()
    }

    private fun attachFinder() {
        finder?.attach(this) { command ->
            val seq = command["seq"]
            val script = when (command["type"].string()) {
                "ah-html-find" -> "AHFind.start(${command["query"]}, ${command["caseSensitive"]}, $seq)"
                "ah-html-find-select" -> "AHFind.select(${command["index"]}, true, $seq)"
                else -> "AHFind.stop()"
            }
            evaluateJavascript(script, null)
        }
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        val handled = super.dispatchTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
            }
            MotionEvent.ACTION_MOVE -> {
                val dx = abs(event.x - downX)
                val dy = abs(event.y - downY)
                if (maxOf(dx, dy) > slop) parent?.requestDisallowInterceptTouchEvent(dx > dy)
            }
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_UP -> parent?.requestDisallowInterceptTouchEvent(false)
        }
        return handled
    }
}
