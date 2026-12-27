package com.naituw.humaninloop.android.webview

import android.content.Context
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebViewCompat
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET
import com.naituw.humaninloop.protocol.MAX_QUOTE_CHARS
import com.naituw.humaninloop.protocol.MAX_TOTAL_ANNOTATIONS
import java.util.UUID
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put

enum class HtmlAnnotationTool { BROWSE, ELEMENT, AREA, TEXT }

data class HtmlAnnotationState(
    val tool: HtmlAnnotationTool = HtmlAnnotationTool.BROWSE,
    val readonly: Boolean = true,
    val entries: List<HtmlAnnotationEntry> = emptyList(),
    val activeNumber: Int? = null,
    val draft: JsonObject? = null,
    val totalCount: Int = entries.size,
    val focusRequest: Int = 0,
) {
    internal val canPick get() = !readonly &&
        entries.size < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET && totalCount < MAX_TOTAL_ANNOTATIONS

    internal fun sync() = buildJsonObject {
        put("type", "ah-html-sync-annotations")
        put("entries", JsonArray(entries.map { entry ->
            // Only send the geometry and relocation fields the overlay needs, never the user's note.
            val fields = Json.encodeToJsonElement<HtmlAnnotationEntry>(entry).jsonObject
            buildJsonObject {
                put("id", entry.number.toString())
                for (name in listOf("kind", "number", "selector", "bbox", "quote", "prefix", "suffix")) {
                    fields[name]?.let { put(name, it) }
                }
            }
        }))
        activeNumber?.let { put("activeId", it.toString()) }
        draft?.let { put("draft", it) }
    }
}

/** A standalone sandbox. Events retain the bundled annotator's type and geometry, without its private nonce. */
@Composable
fun HtmlAnnotatorView(
    source: String,
    modifier: Modifier = Modifier,
    annotations: HtmlAnnotationState = HtmlAnnotationState(),
    initialSelection: JsonObject? = null,
    findController: PageFindController? = null,
    dark: Boolean = isSystemInDarkTheme(),
    onEvent: (JsonObject) -> Unit = {},
) {
    key(source) {
        var failed by remember { mutableStateOf(false) }
        if (failed) {
            SelectionContainer(modifier) { Text(source) }
        } else {
            AndroidView(
                modifier = modifier,
                factory = { context -> HtmlPage(context, source, initialSelection) { failed = true } },
                update = { it.update(annotations, dark, findController, onEvent) },
                onRelease = { it.close() },
            )
        }
    }
}

private class HtmlPage(
    context: Context,
    source: String,
    private var initialSelection: JsonObject?,
    fallback: () -> Unit,
) : AnnotatingWebView(context) {
    private val nonce = UUID.randomUUID().toString()
    private var channel: JavaScriptReplyProxy? = null
    private var state = HtmlAnnotationState()
    private var lastSent: HtmlAnnotationState? = null
    private var dark = false
    private var sentDark: Boolean? = null
    private var finder: PageFindController? = null
    private var findReady = false
    private var onEvent: (JsonObject) -> Unit = {}

    init {
        // Keep the URL token separate from the nonce: the document can read its own location.
        val url = HTML_SANDBOX_BASE + UUID.randomUUID()
        configureOffline(WebMarkdownClient(context, url, source.encodeToByteArray(), fallback))
        if (supportsWebBridge()) {
            val origins = setOf(HTML_SANDBOX_ORIGIN)
            WebViewCompat.addWebMessageListener(this, "__ahHtml", origins) { _, message, origin, isMain, reply ->
                if (!isMain || origin.toString() != HTML_SANDBOX_ORIGIN) return@addWebMessageListener
                val body = message.readObject() ?: return@addWebMessageListener
                if (body["nonce"].string() != nonce) return@addWebMessageListener
                receive(JsonObject(body - "nonce"), reply)
            }
            WebViewCompat.addDocumentStartJavaScript(this, htmlScript(context, nonce), origins)
        }
        loadUrl(url)
    }

    fun update(
        annotations: HtmlAnnotationState,
        dark: Boolean,
        controller: PageFindController?,
        events: (JsonObject) -> Unit,
    ) {
        state = annotations
        this.dark = dark
        onEvent = events
        if (finder !== controller) {
            finder?.detach(this)
            if (findReady) command("ah-html-find-clear")
            finder = controller
        }
        sync()
    }

    private fun sync() {
        if (channel == null) return
        if (lastSent != state) {
            if (lastSent?.tool != state.tool || lastSent?.canPick != state.canPick) {
                command("ah-html-set-tool") {
                    put("tool", state.tool.name.lowercase())
                    put("readonly", !state.canPick)
                }
            }
            channel?.postMessage(state.sync().toString())
            if (lastSent?.activeNumber != state.activeNumber || lastSent?.focusRequest != state.focusRequest) {
                state.activeNumber?.let { number ->
                    command("ah-html-focus-annotation") { put("id", number.toString()) }
                }
            }
            annotate = if (state.canPick && state.tool in listOf(HtmlAnnotationTool.BROWSE, HtmlAnnotationTool.TEXT)) {
                { command("ah-html-capture-selection") }
            } else {
                null
            }
            lastSent = state
        }
        if (sentDark != dark) {
            command("ah-html-set-theme") { put("theme", if (dark) "dark" else "light") }
            sentDark = dark
        }
        if (findReady) finder?.attach(this) { channel?.postMessage(it.toString()) }
    }

    private fun command(type: String, fields: JsonObjectBuilder.() -> Unit = {}) {
        channel?.postMessage(buildJsonObject {
            put("type", type)
            fields()
        }.toString())
    }

    private fun receive(body: JsonObject, reply: JavaScriptReplyProxy) {
        when (body["type"].string()) {
            "ah-html-ready" -> {
                channel = reply
                sync()
                initialSelection?.takeIf { state.canPick }?.let { selection ->
                    command("ah-html-open-selection") { put("pick", selection) }
                }
                initialSelection = null
            }
            "ah-html-find-ready" -> {
                findReady = true
                sync()
            }
            "ah-html-pick-element" -> {
                if (!state.canPick || body["selector"].string() == null || body["bbox"] !is JsonObject) return
            }
            "ah-html-pick-area" -> if (!state.canPick || body["bbox"] !is JsonObject) return
            "ah-html-pick-text" -> {
                val quote = body["quote"].string() ?: return
                if (!state.canPick || quote.isBlank() || quote.codePointCount(0, quote.length) > MAX_QUOTE_CHARS) return
            }
            "ah-html-badge-click" -> {
                val number = body["id"].string()?.toIntOrNull() ?: return
                if (state.entries.none { it.number == number }) return
            }
            "ah-html-selection-state", "ah-html-hint", "ah-html-scroll",
            "ah-html-find-result", "ah-html-find-key", "ah-html-find-selection" -> Unit
            else -> return
        }
        onEvent(body)
    }

    fun close() {
        finder?.detach(this)
        channel = null
        dispose()
    }
}

private fun htmlScript(context: Context, nonce: String) = """
    (() => {
      if (window !== window.top) return;
      const nonce = ${JsonPrimitive(nonce)};
      const channel = window.__ahHtml;
      const send = channel.postMessage.bind(channel), stringify = JSON.stringify, parse = JSON.parse;
      const post = message => send(stringify(message));
      ${context.readScript("HtmlAnnotator/annotator.js")}
      ${context.readScript("WebMarkdown/htmlFindScript.js")}
      const annotator = initAskHumanHtmlAnnotator({nonce, post, isAndroid: true});
      const find = initAskHumanHtmlFind({nonce, post, mac: false});
      channel.onmessage = event => {
        const command = parse(event.data);
        command.nonce = nonce;
        if (command.type === 'ah-html-set-theme') find.setTheme(command.theme);
        if (command.type.startsWith('ah-html-find')) find.handleCommand(command);
        else annotator.handleCommand(command);
      };
    })();
""".trimIndent()
