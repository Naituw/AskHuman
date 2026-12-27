package com.naituw.humaninloop.android.webview

import android.content.Context
import android.os.SystemClock
import android.util.LruCache
import android.webkit.WebView
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonPrimitive
import kotlin.coroutines.resume

/** The drawing document gets only the diagram source and has no access to the Markdown bridge. */
internal class IsolatedMermaidRenderer(private val context: Context) {
    companion object {
        // Bound cached Mermaid SVGs by total UTF-16 byte size (~2 MiB).
        private val svgCache = object : LruCache<Triple<String, Int, Boolean>, String>(2 * 1024 * 1024) {
            override fun sizeOf(key: Triple<String, Int, Boolean>, value: String) = maxOf(1, value.length * 2)
        }

        fun clearCache() = svgCache.evictAll()
    }

    private val queue = Mutex()

    suspend fun draw(source: String, id: Int, dark: Boolean, deferColdRenderUntilMs: Long = 0L): String? {
        if (source.length > 40_000) return null
        val key = Triple(source, id, dark)
        svgCache.get(key)?.let { return it }
        // Defer cold worker WebView allocation until after the push slide finishes so Main stays at 60fps.
        val waitMs = deferColdRenderUntilMs - SystemClock.uptimeMillis()
        if (waitMs > 0L) delay(waitMs)
        svgCache.get(key)?.let { return it }
        return withContext(Dispatchers.Main) {
            queue.withLock {
                val worker = WebView(context)
                try {
                    withTimeoutOrNull(6_000) {
                        suspendCancellableCoroutine<String?> { result ->
                            fun finish(svg: String?) {
                                if (result.isActive) result.resume(svg)
                            }
                            worker.configureOffline(object : WebMarkdownClient(context, DIAGRAM_URL, onFailure = {
                                finish(null)
                            }) {
                                override fun onPageFinished(view: WebView, url: String) {
                                    if (url != DIAGRAM_URL || !result.isActive) return
                                    // evaluateJavascript cannot unwrap a JavaScript Promise.
                                    view.evaluateJavascript(
                                        """
                                        Promise.resolve().then(() => drawDiagram(${JsonPrimitive(source)}, $id, $dark))
                                          .then(svg => __ahDiagram.postMessage(svg), () => __ahDiagram.postMessage(''));
                                        """.trimIndent(),
                                        null,
                                    )
                                }
                            })
                            WebViewCompat.addWebMessageListener(worker, "__ahDiagram", setOf(APP_ORIGIN)) {
                                    _, message, origin, mainFrame, _ ->
                                if (WebSecurityPolicy.acceptsMessage(origin.toString(), mainFrame) &&
                                    message.type == WebMessageCompat.TYPE_STRING
                                ) {
                                    finish(message.data?.takeIf { it.isNotBlank() })
                                }
                            }
                            val density = context.resources.displayMetrics.density
                            worker.layout(0, 0, (350 * density).toInt(), (740 * density).toInt())
                            worker.loadUrl(DIAGRAM_URL)
                        }
                    }?.also { svgCache.put(key, it) }
                } finally {
                    worker.destroy()
                }
            }
        }
    }
}
