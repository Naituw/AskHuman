package com.naituw.humaninloop.android.webview

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewAssetLoader
import androidx.webkit.WebViewFeature
import java.io.IOException
import java.io.InputStream

data class InlineImage(val mimeType: String, val stream: InputStream)

/** Called on WebView's interception thread. Open only local cache entries. WebView closes the stream. */
fun interface InlineAssetProvider {
    fun open(assetId: String): InlineImage?
}

internal data class InlineAccess(
    val authorizedAssetIds: Set<String> = emptySet(),
    val provider: InlineAssetProvider? = null,
)

@SuppressLint("SetJavaScriptEnabled")
@Suppress("DEPRECATION")
internal fun WebView.configureOffline(client: WebViewClient) {
    webViewClient = client
    settings.apply {
        allowFileAccess = false
        allowContentAccess = false
        blockNetworkLoads = true
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        cacheMode = WebSettings.LOAD_NO_CACHE
        useWideViewPort = true
        loadWithOverviewMode = false
        layoutAlgorithm = WebSettings.LayoutAlgorithm.NORMAL
        textZoom = 100
        javaScriptCanOpenWindowsAutomatically = false
        javaScriptEnabled = true
    }
    applyWebDarkMode(isNightMode = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES)
}

@Suppress("DEPRECATION")
internal fun WebView.applyWebDarkMode(isNightMode: Boolean) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        // With values-night/themes.xml setting isLightTheme=false and <meta name="color-scheme" content="light dark">,
        // Chromium WebView evaluates prefers-color-scheme: dark directly without algorithmic inversion.
        if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
            WebSettingsCompat.setAlgorithmicDarkeningAllowed(settings, false)
        }
    } else {
        if (WebViewFeature.isFeatureSupported(WebViewFeature.FORCE_DARK_STRATEGY)) {
            WebSettingsCompat.setForceDarkStrategy(settings, WebSettingsCompat.DARK_STRATEGY_WEB_THEME_DARKENING_ONLY)
        }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.FORCE_DARK)) {
            WebSettingsCompat.setForceDark(
                settings,
                if (isNightMode) WebSettingsCompat.FORCE_DARK_ON else WebSettingsCompat.FORCE_DARK_OFF,
            )
        }
    }
}

internal open class WebMarkdownClient(
    context: Context,
    private val mainUrl: String = APP_BASE_URL,
    private val standalone: ByteArray? = null,
    private val onFailure: () -> Unit,
) : WebViewClient() {
    private val assets = WebViewAssetLoader.AssetsPathHandler(context)
    private val loader = WebViewAssetLoader.Builder()
        .setDomain(APP_ORIGIN.removePrefix("https://"))
        .addPathHandler("/web-markdown/") { path -> assets.handle("WebMarkdown/$path") }
        .addPathHandler("/html-annotator/") { path -> assets.handle("HtmlAnnotator/$path") }
        .build()

    val documents = HtmlDocuments()

    @Volatile
    var inlineAccess = InlineAccess()

    override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse {
        val url = request.url.toString()
        if (request.method != "GET" || (request.isForMainFrame && url != mainUrl)) return denied()
        if (standalone != null) {
            return if (request.isForMainFrame && url == mainUrl) html(standalone) else denied()
        }

        // Keep the authorization snapshot and the matching provider together across page reuse.
        val access = inlineAccess
        return when (val resource = WebSecurityPolicy.classify(url, access.authorizedAssetIds)) {
            WebResource.AppAsset -> loader.shouldInterceptRequest(request.url)?.takeIf { it.data != null } ?: missing()
            is WebResource.Image -> {
                val image = try {
                    access.provider?.open(resource.assetId)
                } catch (_: IOException) {
                    null
                } ?: return missing()
                WebResourceResponse(
                    image.mimeType, null, 200, "OK",
                    mapOf("Cache-Control" to "no-store", "X-Content-Type-Options" to "nosniff"),
                    image.stream,
                )
            }
            is WebResource.Sandbox -> documents[resource.token]?.let(::html) ?: missing()
            WebResource.Denied -> denied()
        }
    }

    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true

    @Deprecated("For legacy WebView callbacks")
    override fun shouldOverrideUrlLoading(view: WebView, url: String) = true

    override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
        if (request.isForMainFrame) onFailure()
    }

    override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        onFailure()
        return true
    }

    private fun html(bytes: ByteArray) = WebResourceResponse(
        "text/html", "utf-8", 200, "OK",
        sandboxHeaders + ("Content-Length" to bytes.size.toString()), bytes.inputStream(),
    )

    private fun denied() = emptyResponse(403, "Forbidden")
    private fun missing() = emptyResponse(404, "Not Found")

    private fun emptyResponse(code: Int, reason: String) = WebResourceResponse(
        "text/plain", "utf-8", code, reason, mapOf("Cache-Control" to "no-store"), null,
    )
}
