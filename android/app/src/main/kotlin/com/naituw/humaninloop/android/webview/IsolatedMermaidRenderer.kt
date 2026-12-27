package com.naituw.humaninloop.android.webview

import android.content.Context
import android.webkit.WebView
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonPrimitive
import kotlin.coroutines.resume

/** The drawing document gets only the diagram source and has no access to the Markdown bridge. */
internal class IsolatedMermaidRenderer(private val context: Context) {
    private val queue = Mutex()

    suspend fun draw(source: String, id: Int, dark: Boolean): String? {
        if (source.length > 40_000) return null
        return withContext(Dispatchers.Main) {
            queue.withLock {
                val worker = WebView(context)
                try {
                    withTimeoutOrNull(6_000) {
                        suspendCancellableCoroutine { result ->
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
                    }
                } finally {
                    worker.destroy()
                }
            }
        }
    }
}
