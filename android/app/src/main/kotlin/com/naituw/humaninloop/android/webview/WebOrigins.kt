package com.naituw.humaninloop.android.webview

const val APP_ORIGIN = "https://appassets.askhuman.invalid"
const val APP_BASE_URL = "$APP_ORIGIN/web-markdown/index.html"
const val INLINE_IMAGE_ORIGIN = "https://inline.askhuman.invalid"
const val INLINE_IMAGE_BASE = "$INLINE_IMAGE_ORIGIN/img/"
const val HTML_SANDBOX_ORIGIN = "https://sandbox.askhuman.invalid"
const val HTML_SANDBOX_BASE = "$HTML_SANDBOX_ORIGIN/"

internal const val DIAGRAM_URL = "$APP_ORIGIN/web-markdown/diagram.html"
internal const val SOURCE_URL = "$APP_ORIGIN/web-markdown/source.html"

internal val sandboxHeaders = mapOf(
    "Content-Security-Policy" to (
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
            "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
            "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'"
        ),
    "Content-Type" to "text/html; charset=utf-8",
    "Referrer-Policy" to "no-referrer",
    "Cache-Control" to "no-store",
    "X-Content-Type-Options" to "nosniff",
)

internal sealed interface WebResource {
    data object AppAsset : WebResource
    data class Image(val assetId: String) : WebResource
    data class Sandbox(val token: String) : WebResource
    data object Denied : WebResource
}

internal object WebSecurityPolicy {
    private val appPath = Regex("(?:web-markdown|html-annotator)/[A-Za-z0-9_-]+(?:[.][A-Za-z0-9_-]+)*")
    private val imagePath = Regex("([A-Za-z0-9_-]+)(?:[?]v=[0-9]+)?")
    val token = Regex("[A-Za-z0-9_-]{1,64}")

    fun acceptsMessage(sourceOrigin: String, isMainFrame: Boolean): Boolean =
        isMainFrame && sourceOrigin == APP_ORIGIN

    // Check the encoded URL before any path decoding or asset lookup.
    fun classify(url: String, authorizedAssetIds: Set<String>): WebResource {
        when {
            url.startsWith("$APP_ORIGIN/") -> {
                if (appPath.matches(url.removePrefix("$APP_ORIGIN/"))) return WebResource.AppAsset
            }
            url.startsWith(INLINE_IMAGE_BASE) -> {
                val id = imagePath.matchEntire(url.removePrefix(INLINE_IMAGE_BASE))?.groupValues?.get(1)
                if (id != null && id in authorizedAssetIds) return WebResource.Image(id)
            }
            url.startsWith(HTML_SANDBOX_BASE) -> {
                val key = url.removePrefix(HTML_SANDBOX_BASE)
                if (token.matches(key)) return WebResource.Sandbox(key)
            }
        }
        return WebResource.Denied
    }
}

internal data class RenderId(val lease: Long, val rev: Long)

// Registration happens on the UI thread. WebView reads documents on an interception thread.
internal class HtmlDocuments {
    private val documents = linkedMapOf<String, ByteArray>()
    private var active: RenderId? = null

    @Synchronized
    fun reset(render: RenderId? = null) {
        active = render
        documents.clear()
    }

    @Synchronized
    fun register(render: RenderId, token: String, html: String): Boolean {
        if (render != active || !WebSecurityPolicy.token.matches(token)) return false
        val bytes = html.encodeToByteArray()
        if (bytes.size > 512 * 1024) return false
        if (documents.size == 32 && token !in documents) documents.remove(documents.keys.first())
        documents[token] = bytes
        return true
    }

    @Synchronized
    operator fun get(token: String): ByteArray? = documents[token]
}
