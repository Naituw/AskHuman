package com.naituw.humaninloop.android.webview

import android.content.Context
import android.graphics.Color
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.viewinterop.AndroidView
import androidx.webkit.WebViewCompat
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

internal data class SourceSelection(
    val start: Int,
    val end: Int,
    val quote: String,
    val lineStart: Int,
    val lineEnd: Int,
    val overlapId: Int? = null,
) {
    companion object {
        fun parse(payload: JsonObject): SourceSelection? {
            val quote = payload["quote"].string() ?: return null
            val start = payload["start"].int() ?: return null
            val end = payload["end"].int() ?: return null
            if (quote.isBlank() || start < 0 || end <= start) return null
            return SourceSelection(
                start, end, quote,
                payload["lineStart"].int() ?: return null,
                payload["lineEnd"].int() ?: return null,
                payload["overlapId"].int(),
            )
        }
    }
}

internal data class SourceNote(val id: Int, val start: Int, val end: Int, val quote: String)

@Composable
internal fun SourceWebView(
    text: String,
    filename: String,
    language: String? = null,
    lines: LongRange? = null,
    wrap: Boolean = false,
    annotatable: Boolean = false,
    notes: List<SourceNote> = emptyList(),
    pending: SourceSelection? = null,
    jumpNoteId: Int? = null,
    findController: PageFindController? = null,
    onFindResult: (JsonObject) -> Unit = {},
    onSelection: (SourceSelection?) -> Unit = {},
    onAddAnnotation: (SourceSelection) -> Unit = {},
    onNoteTap: (Int) -> Unit = {},
    onFailed: () -> Unit = {},
    dark: Boolean = isSystemInDarkTheme(),
    modifier: Modifier = Modifier,
) {
    val fail by rememberUpdatedState(onFailed)
    if (!supportsWebBridge()) {
        LaunchedEffect(Unit) { fail() }
        return
    }
    val fontSizePx = (14f * LocalConfiguration.current.fontScale).coerceIn(11f, 28f)
    val input = SourceInput(
        SourceDocument(text, filename, language, lines, annotatable),
        wrap, fontSizePx, notes, pending, jumpNoteId,
    )
    AndroidView(
        modifier = modifier,
        factory = { context -> SourcePage(context) { fail() } },
        update = { page ->
            page.onFindResult = onFindResult
            page.onSelection = onSelection
            page.onAddAnnotation = onAddAnnotation
            page.onNoteTap = onNoteTap
            page.update(input, dark, findController)
        },
        onRelease = { it.close() },
    )
}

private data class SourceDocument(
    val text: String,
    val filename: String,
    val language: String?,
    val lines: LongRange?,
    val annotatable: Boolean,
)

private class SourceInput(
    val document: SourceDocument,
    val wrap: Boolean,
    val fontSizePx: Float,
    val notes: List<SourceNote>,
    val pending: SourceSelection?,
    val jumpNoteId: Int?,
) {
    private fun noteList() = JsonArray(notes.map { note ->
        buildJsonObject {
            put("id", note.id)
            put("start", note.start)
            put("end", note.end)
            put("quote", note.quote)
        }
    })

    private fun anchor() = pending?.let {
        buildJsonObject {
            put("start", it.start)
            put("end", it.end)
        }
    } ?: JsonNull

    fun renderScript(): String {
        val options = buildJsonObject {
            put("filename", document.filename)
            put("language", document.language)
            put("lines", document.lines?.let { range ->
                buildJsonObject {
                    put("start", range.first)
                    put("end", range.last)
                }
            } ?: JsonNull)
            put("wrap", wrap)
            put("fontSize", fontSizePx)
            put("annotatable", document.annotatable)
            put("notes", noteList())
            put("pending", anchor())
        }
        return "AHSource.render(${JsonPrimitive(document.text)}, $options)"
    }

    fun updateScript(old: SourceInput) = buildString {
        if (old.wrap != wrap) append("AHSource.setWrap($wrap);")
        if (old.fontSizePx != fontSizePx) append("AHSource.setFontSize($fontSizePx);")
        if (old.notes != notes) append("AHSource.setNotes(${noteList()});")
        if (old.pending != pending) append("AHSource.setPending(${anchor()});")
    }
}

private class SourcePage(context: Context, private val onFailure: () -> Unit) : AnnotatingWebView(context) {
    private var ready = false
    private var appliedDark: Boolean? = null
    private var input: SourceInput? = null
    private var drawn: SourceInput? = null
    private var finder: PageFindController? = null
    private var currentSelection: SourceSelection? = null
    var onFindResult: (JsonObject) -> Unit = {}
    var onSelection: (SourceSelection?) -> Unit = {}
    var onAddAnnotation: (SourceSelection) -> Unit = {}
    var onNoteTap: (Int) -> Unit = {}

    init {
        setBackgroundColor(Color.TRANSPARENT)
        configureOffline(WebMarkdownClient(context, mainUrl = SOURCE_URL, onFailure = onFailure))
        val origins = setOf(APP_ORIGIN)
        WebViewCompat.addWebMessageListener(this, "__ahNative", origins) { _, message, sourceOrigin, isMainFrame, _ ->
            if (!WebSecurityPolicy.acceptsMessage(sourceOrigin.toString(), isMainFrame)) return@addWebMessageListener
            message.readObject()?.let(::receive)
        }
        WebViewCompat.addDocumentStartJavaScript(this, bridgeScript, origins)
        loadUrl(SOURCE_URL)
    }

    fun update(next: SourceInput, dark: Boolean, controller: PageFindController?) {
        if (appliedDark != dark) {
            applyWebDarkMode(dark)
            appliedDark = dark
        }
        if (finder !== controller) {
            finder?.detach(this)
            if (ready) evaluateJavascript("AHFind.stop()", null)
            finder = controller
        }
        input = next
        annotate = if (next.document.annotatable) ::annotateSelection else null
        drawIfNeeded()
    }

    private fun drawIfNeeded() {
        val next = input ?: return
        if (!ready) return
        val old = drawn
        drawn = next
        if (old == null || old.document != next.document) {
            if (currentSelection != null) {
                currentSelection = null
                onSelection(null)
            }
            // render() resets the full-text match list. Reattach to replay any active query.
            finder?.detach(this)
            evaluateJavascript(next.renderScript()) { result ->
                if (result != "1" && drawn?.document == next.document) onFailure()
            }
        } else {
            val script = next.updateScript(old)
            if (script.isNotEmpty()) evaluateJavascript(script, null)
        }
        val id = next.jumpNoteId
        if (id != null && id != old?.jumpNoteId && next.notes.any { it.id == id }) {
            evaluateJavascript("AHSource.scrollToNote($id)", null)
        }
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

    private fun annotateSelection() {
        val selection = currentSelection ?: return
        val overlap = selection.overlapId
        if (overlap != null) onNoteTap(overlap) else onAddAnnotation(selection)
    }

    private fun receive(message: JsonObject) {
        val payload = message["payload"] as? JsonObject ?: return
        when (message["name"].string()) {
            "source" -> when (payload["type"].string()) {
                "ready" -> {
                    ready = true
                    drawIfNeeded()
                }
                "selection" -> {
                    currentSelection = SourceSelection.parse(payload)
                    onSelection(currentSelection)
                }
                "noteTap" -> payload["id"].int()?.let(onNoteTap)
            }
            "find" -> onFindResult(payload)
        }
    }

    fun close() {
        finder?.detach(this)
        drawn = null
        input = null
        if (ready) evaluateJavascript("AHSource.reset()", null)
        dispose()
    }
}
