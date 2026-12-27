package com.naituw.humaninloop.android

import android.net.Uri
import android.webkit.WebResourceRequest
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.naituw.humaninloop.android.webview.APP_BASE_URL
import com.naituw.humaninloop.android.webview.APP_ORIGIN
import com.naituw.humaninloop.android.webview.HTML_SANDBOX_BASE
import com.naituw.humaninloop.android.webview.INLINE_IMAGE_BASE
import com.naituw.humaninloop.android.webview.WebMarkdownCallbacks
import com.naituw.humaninloop.android.webview.WebMarkdownClient
import com.naituw.humaninloop.android.webview.WebMarkdownView
import com.naituw.humaninloop.android.webview.WebSecurityPolicy
import com.naituw.humaninloop.android.webview.WebViewPool
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Verifies real Chromium WebView + WebViewAssetLoader + WebMessageListener rendering and
 * security boundaries on the Android emulator.
 */
@RunWith(AndroidJUnit4::class)
class WebMarkdownBridgeInstrumentedTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun rendersRichMarkdownMermaidAndHtmlViaWebMessageBridge() {
        val settled = AtomicBoolean(false)
        val measuredHeightPx = AtomicInteger(0)
        val jsErrors = mutableListOf<String>()

        val richMarkdown = """
            # Cold Launch Benchmark

            | Metric | Before | After |
            | --- | ---: | ---: |
            | First frame | 710 ms | 480 ms |
            | Input ready | 820 ms | 610 ms |

            ```mermaid
            flowchart LR
              Boot --> Render --> Interactive
            ```

            ```html
            <div style="padding:8px;font-family:sans-serif">Sandboxed HTML OK</div>
            ```
        """.trimIndent()

        composeRule.setContent {
            Box(
                Modifier
                    .fillMaxWidth()
                    .onSizeChanged { measuredHeightPx.set(it.height) },
            ) {
                WebMarkdownView(
                    source = richMarkdown,
                    callbacks = WebMarkdownCallbacks(
                        onSettled = { settled.set(true) },
                        onLog = { msg -> synchronized(jsErrors) { jsErrors.add(msg) } },
                    ),
                )
            }
        }

        composeRule.waitUntil(timeoutMillis = 15_000L) {
            settled.get() && measuredHeightPx.get() > 200
        }

        assertTrue("WebMarkdownView must settle via WebMessageListener", settled.get())
        assertTrue(
            "WebMarkdownView height must expand past initial placeholder (was ${measuredHeightPx.get()}px)",
            measuredHeightPx.get() > 200,
        )
        assertTrue("Unexpected JS errors: $jsErrors", jsErrors.isEmpty())

        composeRule.runOnIdle {
            WebViewPool.shutdown()
        }
    }

    @Test
    fun interceptsAndDeniesUnauthorizedUrlsAndOrigins() {
        val context = composeRule.activity.applicationContext
        val client = WebMarkdownClient(context = context, onFailure = {})
        val dummyView = composeRule.runOnIdle { WebView(context) }

        try {
            // Valid app asset is served (AssetsPathHandler uses the 3-arg WebResourceResponse constructor where statusCode defaults to 0).
            val appAsset = client.shouldInterceptRequest(dummyView, fakeRequest(APP_BASE_URL, mainFrame = true))
            assertTrue(
                "App asset must be served with non-null stream and OK status (got status=${appAsset.statusCode})",
                appAsset.data != null && (appAsset.statusCode == 0 || appAsset.statusCode == 200),
            )
            appAsset.data?.close()

            // External HTTPS URL is denied 403.
            val external = client.shouldInterceptRequest(
                dummyView,
                fakeRequest("https://example.invalid/tracker.png", mainFrame = false),
            )
            assertEquals(403, external.statusCode)

            // File URI is denied 403.
            val fileUrl = client.shouldInterceptRequest(
                dummyView,
                fakeRequest("file:///etc/hosts", mainFrame = false),
            )
            assertEquals(403, fileUrl.statusCode)

            // Unauthorized inline assetId is denied 403.
            val unauthorizedInline = client.shouldInterceptRequest(
                dummyView,
                fakeRequest("${INLINE_IMAGE_BASE}unauthorized-asset-123", mainFrame = false),
            )
            assertEquals(403, unauthorizedInline.statusCode)

            // Unregistered HTML sandbox token returns 404 (not 200).
            val unknownSandbox = client.shouldInterceptRequest(
                dummyView,
                fakeRequest("${HTML_SANDBOX_BASE}missing-token", mainFrame = false),
            )
            assertEquals(404, unknownSandbox.statusCode)

            // Main-frame + exact origin guard for WebMessageListener.
            assertTrue(WebSecurityPolicy.acceptsMessage(APP_ORIGIN, isMainFrame = true))
            assertFalse(WebSecurityPolicy.acceptsMessage(APP_ORIGIN, isMainFrame = false))
            assertFalse(WebSecurityPolicy.acceptsMessage("https://evil.example.invalid", isMainFrame = true))
        } finally {
            composeRule.runOnIdle { dummyView.destroy() }
        }
    }

    private fun fakeRequest(url: String, mainFrame: Boolean): WebResourceRequest = object : WebResourceRequest {
        override fun getUrl(): Uri = Uri.parse(url)
        override fun isForMainFrame(): Boolean = mainFrame
        override fun isRedirect(): Boolean = false
        override fun hasGesture(): Boolean = false
        override fun getMethod(): String = "GET"
        override fun getRequestHeaders(): MutableMap<String, String> = mutableMapOf()
    }
}
