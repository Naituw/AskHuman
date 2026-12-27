package com.naituw.humaninloop.android.webview

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.SystemClock
import android.webkit.WebView
import android.widget.Toast
import com.naituw.humaninloop.android.R
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.naituw.humaninloop.markdown.LinkAction
import com.naituw.humaninloop.markdown.LinkPolicy
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

internal fun supportsWebBridge() =
    WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER) &&
        WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)

internal fun Context.readScript(path: String) = assets.open(path).bufferedReader().use { it.readText() }

internal fun WebMessageCompat.readObject(): JsonObject? {
    if (type != WebMessageCompat.TYPE_STRING) return null
    return try {
        Json.parseToJsonElement(data ?: return null) as? JsonObject
    } catch (_: SerializationException) {
        null
    }
}

internal fun JsonElement?.string() = (this as? JsonPrimitive)?.takeIf { it.isString }?.content
internal fun JsonElement?.int() = (this as? JsonPrimitive)?.intOrNull
internal fun JsonElement?.boolean() = (this as? JsonPrimitive)?.booleanOrNull

internal fun WebMarkdownCallbacks.openInlineAsset(options: WebMarkdownOptions, fields: JsonObject) {
    val href = fields["href"].string() ?: return
    val action = options.classifyInlineLink(href)
    if (action is LinkAction.LocalFile) {
        val isDocImage = options.attachmentLinks && !fields["refKey"].string().isNullOrEmpty()
        if (onInlineAssetTap != null) return onInlineAssetTap.invoke(action, isDocImage)
        if (onOpenInlineAsset != null) return onOpenInlineAsset.invoke(action, fields["rect"] as? JsonObject)
    }
    onLink(action)
}

private fun JsonObject.renderId(): RenderId? {
    val lease = (get("lease") as? JsonPrimitive)?.longOrNull ?: return null
    val rev = (get("rev") as? JsonPrimitive)?.longOrNull ?: return null
    return RenderId(lease, rev)
}

// Several bundled events (including registerHtml) have no revision in their payload.
// Stamp the envelope synchronously, before crossing the WebView message queue.
internal val bridgeScript = """
    (() => {
      if (window !== window.top) return;
      const native = window.__ahNative, pending = new Map();
      let lease = 0, rev = 0, nextId = 0;
      document.addEventListener('DOMContentLoaded', () => {
        const style = document.createElement('style');
        style.id = 'ah-android-typography';
        style.textContent = `
          @supports not (font: -apple-system-body) {
            html, body, #content { width: 100%; max-width: 100%; box-sizing: border-box; }
            body {
              font-family: system-ui, -apple-system, Roboto, "Noto Sans CJK SC", sans-serif;
              font-size: calc(16px * var(--ah-font-scale, 1));
              line-height: 1.48;
            }
            .has-bar > .blk-bar {
              font-family: system-ui, -apple-system, Roboto, sans-serif;
              font-size: calc(12px * var(--ah-font-scale, 1));
            }
          }
          .mermaid-block[data-mermaid-pending] > pre,
          .mermaid-block[data-mermaid-pending] > .code-copy { display: none; }
          .mermaid-block[data-mermaid-pending] > .mermaid-status {
            padding: 12px 14px;
            border: 0.5px solid var(--border);
            border-radius: 8px;
            background: rgba(127, 127, 127, 0.08);
          }`;
        document.head.appendChild(style);
      }, { once: true });
      window.AHConfig = { inlineImageBase: "$INLINE_IMAGE_BASE", htmlSandboxBase: "$HTML_SANDBOX_BASE" };
      function send(name, payload, id) {
        native.postMessage(JSON.stringify({name, payload, id, lease, rev}));
      }
      native.onmessage = event => {
        const {id, value} = JSON.parse(event.data);
        const request = pending.get(id);
        if (!request) return;
        pending.delete(id);
        if (value == null && request.name === 'drawDiagram') request.reject(Error('Diagram unavailable'));
        else request.resolve(value);
      };
      window.AHHost = {
        setFontScale(scale) {
          const style = document.documentElement.style;
          const value = String(scale);
          if (style.getPropertyValue('--ah-font-scale') !== value) style.setProperty('--ah-font-scale', value);
        },
        post(name, payload) { send(name, payload); },
        invoke(name, payload) {
          return new Promise((resolve, reject) => {
            const id = ++nextId;
            pending.set(id, {name, resolve, reject});
            try { send(name, payload, id); }
            catch (error) { pending.delete(id); reject(error); }
          });
        },
        bind(l, r) {
          for (const request of pending.values()) request.reject(Error('Document released'));
          pending.clear();
          lease = l;
          rev = r;
        }
      };
      window.addEventListener('pagehide', () => AHHost.bind(0, 0));
      window.addEventListener('error', e => AHHost.post('log', String(e.message).slice(0, 500)));
      window.addEventListener('click', e => {
        if (e.defaultPrevented || !e.isTrusted) return;
        const link = e.target.closest && e.target.closest('a[href]');
        if (!link) return;
        e.preventDefault();
        AHHost.post('openLink', link.getAttribute('href'));
      });
    })();
""".trimIndent()

internal class AndroidWebBridge(
    private val view: WebView,
    private val client: WebMarkdownClient,
    private val onReady: () -> Unit,
    private val onHeight: (Int, Boolean) -> Unit,
    private val onFailed: () -> Unit,
) {
    private val scope = MainScope()
    private val diagrams = IsolatedMermaidRenderer(view.context)
    private var current: RenderId? = null
    private var firstDiagramId: Int? = null
    private var boundAtUptimeMs = 0L
    private var imageVersion = 0
    private var selection: MarkdownSelection? = null
    private var htmlSelected = false
    var callbacks = WebMarkdownCallbacks()
    var options = WebMarkdownOptions()
    var annotations = MarkdownAnnotations()

    init {
        val origins = setOf(APP_ORIGIN)
        WebViewCompat.addWebMessageListener(view, "__ahNative", origins) { _, message, sourceOrigin, isMainFrame, reply ->
            if (!WebSecurityPolicy.acceptsMessage(sourceOrigin.toString(), isMainFrame)) return@addWebMessageListener
            message.readObject()?.let { receive(it, reply) }
        }
        WebViewCompat.addDocumentStartJavaScript(view, bridgeScript, origins)
        // render.js copies this function into inline HTML cards for text selection.
        val annotator = view.context.readScript("HtmlAnnotator/annotator.js")
        WebViewCompat.addDocumentStartJavaScript(
            view,
            "if (window === window.top) { $annotator\nwindow.initAskHumanHtmlAnnotator = initAskHumanHtmlAnnotator; }",
            origins,
        )
    }

    fun bind(render: RenderId?) {
        current = render
        firstDiagramId = null
        boundAtUptimeMs = if (render != null) SystemClock.uptimeMillis() else 0L
        scope.coroutineContext.cancelChildren()
        selection = null
        htmlSelected = false
        client.documents.reset(render)
        if (render == null) {
            callbacks = WebMarkdownCallbacks()
            options = WebMarkdownOptions()
            annotations = MarkdownAnnotations()
        }
        client.inlineAccess = InlineAccess(options.authorizedAssetIds, options.assetProvider)
    }

    fun annotate() {
        if (htmlSelected && annotations.allowsHtmlAnnotations) {
            view.evaluateJavascript("AH.captureHtmlSelection()", null)
        } else if (annotations.enabled) {
            val anchor = selection ?: return
            val overlap = anchor.overlapId
            if (overlap != null) callbacks.onNoteTap(overlap)
            else if (annotations.canAdd(anchor.quote)) callbacks.onAddAnnotation(anchor)
        }
    }

    private fun receive(message: JsonObject, reply: JavaScriptReplyProxy) {
        val name = message["name"].string() ?: return
        val body = message["payload"] ?: JsonNull
        val fields = body as? JsonObject
        val id = message["id"].int()
        val render = current
        val sender = message.renderId()
        if (render == null && sender == RenderId(0, 0)) {
            when (name) {
                "ready" -> onReady()
                "failed" -> onFailed()
                "log" -> body.string()?.let(callbacks.onLog)
            }
            return
        }
        if (render == null || render != sender ||
            (fields != null && ("lease" in fields || "rev" in fields) && fields.renderId() != render)
        ) {
            if (id != null) reply.complete(id, null)
            return
        }
        if (id != null) {
            scope.launch {
                var value: String? = null
                try {
                    value = when (name) {
                        "drawDiagram" -> fields?.let { drawDiagram(it) }
                        "documentThumbnail" -> fields?.get("href").string()?.let { href ->
                            withTimeoutOrNull(6_000) { callbacks.documentThumbnail(href)?.asJpegBase64() }
                        }
                        else -> null
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    callbacks.onLog("Unable to complete $name")
                } finally {
                    if (current == render) reply.complete(id, value)
                }
            }
            return
        }

        when (name) {
            "height", "rendered" -> fields?.get("height").int()?.let { onHeight(it, name == "rendered") }
            "copy" -> body.string()?.takeIf { it.length <= BLOCK_LIMIT }?.let { text ->
                // Guard Android's 1 MB Binder transaction buffer (especially for multi-byte CJK payloads on Android 15).
                if (text.toByteArray(Charsets.UTF_8).size > MAX_CLIPBOARD_BYTES) {
                    Toast.makeText(view.context, R.string.clipboard_too_large, Toast.LENGTH_LONG).show()
                } else {
                    try {
                        view.context.getSystemService(ClipboardManager::class.java)
                            ?.setPrimaryClip(ClipData.newPlainText("", text))
                    } catch (_: RuntimeException) {
                        Toast.makeText(view.context, R.string.clipboard_too_large, Toast.LENGTH_LONG).show()
                    }
                }
            }
            "expand" -> fields?.let(callbacks.onExpand)
            "openLink" -> body.string()?.let { callbacks.onLink(LinkPolicy.classify(it, options.allowedRefKeys)) }
            "openInlineAsset" -> fields?.let { callbacks.openInlineAsset(options, it) }
            "loadInlineImage" -> {
                val assetId = fields?.get("assetId").string() ?: return
                if (assetId !in client.inlineAccess.authorizedAssetIds) return
                scope.launch {
                    val changed = try {
                        callbacks.loadInlineImage(assetId)
                    } catch (_: IOException) {
                        false
                    }
                    if (changed && current == render) {
                        view.evaluateJavascript("AH.refreshInlineImage(${JsonPrimitive(assetId)}, ${++imageVersion})", null)
                    }
                }
            }
            "registerHtml" -> {
                val token = fields?.get("token").string() ?: return
                val html = fields?.get("html").string() ?: return
                if (client.documents.register(render, token, html)) {
                    view.evaluateJavascript("AH.mountHtml(${JsonPrimitive(token)})", null)
                }
            }
            "htmlSelection" -> htmlSelected = fields?.get("selected").boolean() == true
            "selection" -> {
                selection = fields?.let(MarkdownSelection::parse)
                callbacks.onSelection(selection)
            }
            "noteTap" -> body.int()?.takeIf { id -> annotations.notes.any { it.id == id } }?.let(callbacks.onNoteTap)
            "notes" -> (body as? JsonArray)?.let(callbacks.onNotes)
            "find" -> fields?.let(callbacks.onFind)
            "log" -> body.string()?.let(callbacks.onLog)
            "failed" -> onFailed()
        }
    }

    private suspend fun drawDiagram(request: JsonObject): String? {
        val source = request["source"].string() ?: return null
        val id = request["id"].int() ?: return null
        val dark = request["dark"].boolean() ?: return null
        // render.js keeps incrementing IDs across pool leases. SVG IDs only need to be unique within this render.
        val first = firstDiagramId ?: id.also { firstDiagramId = it }
        return diagrams.draw(source, id - first + 1, dark, deferColdRenderUntilMs = boundAtUptimeMs + COLD_DIAGRAM_DEFER_MS)
    }

    private fun JavaScriptReplyProxy.complete(id: Int, value: String?) {
        postMessage(buildJsonObject {
            put("id", id)
            put("value", JsonPrimitive(value))
        }.toString())
    }
}

internal const val BLOCK_LIMIT = 1_000_000
private const val MAX_CLIPBOARD_BYTES = 256 * 1024
private const val COLD_DIAGRAM_DEFER_MS = 300L
