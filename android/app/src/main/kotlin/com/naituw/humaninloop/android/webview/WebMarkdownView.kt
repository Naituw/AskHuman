package com.naituw.humaninloop.android.webview

import android.view.View
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.viewinterop.AndroidView
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.markdown.AgentRefs
import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.Inlines
import com.naituw.humaninloop.markdown.LinkAction
import com.naituw.humaninloop.markdown.LinkPolicy
import com.naituw.humaninloop.markdown.MarkdownBlock
import com.naituw.humaninloop.markdown.MarkdownInline
import com.naituw.humaninloop.markdown.NativeMarkdown
import com.naituw.humaninloop.markdown.TodoRefs
import com.naituw.humaninloop.protocol.InlineAssetRef
import com.naituw.humaninloop.protocol.InlineAssetStatus
import com.naituw.humaninloop.protocol.MAX_ANNOTATIONS
import com.naituw.humaninloop.protocol.MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET
import com.naituw.humaninloop.protocol.MAX_QUOTE_CHARS
import com.naituw.humaninloop.protocol.MAX_TOTAL_ANNOTATIONS
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlin.math.roundToInt

data class AgentRefRenderEntry(
    val agentKind: String,
    val title: String?,
    val state: String,
    val resolvedId: String?,
    val ambiguous: Boolean = false,
)

data class WebMarkdownOptions(
    val inlineRefs: List<InlineAssetRef> = emptyList(),
    val assetProvider: InlineAssetProvider? = null,
    val inlineAutoUpgrade: Boolean = false,
    val attachmentLinks: Boolean = false,
    val projectFileLinks: Boolean = false,
    val todoRefs: Map<String, String> = emptyMap(),
    val agentRefs: Map<String, AgentRefRenderEntry> = emptyMap(),
    val tableSurface: String = "",
    val strings: Map<String, String> = emptyMap(),
) {
    internal val allowedRefKeys = inlineRefs.flatMap { it.refKeys }.toSet()
    internal val authorizedAssetIds = inlineRefs.mapNotNull { ref ->
        ref.asset?.takeIf { ref.status == InlineAssetStatus.FILE && it.isImage }?.assetId
    }.toSet()

    internal fun classifyInlineLink(href: String): LinkAction {
        // The gateway checks the authored refKey and resolves parent segments against the document's project.
        if (attachmentLinks && isDocumentPath(href, projectFileLinks)) {
            val ref = InlineRefKey.normalize(href)
            if (ref != null && isDocumentPath(ref.canonical, projectFileLinks)) {
                return LinkAction.LocalFile(ref.canonical, ref.lineRange?.start, ref.lineRange?.end, ref.refKey)
            }
        }
        return LinkPolicy.classify(href, allowedRefKeys)
    }
}

// WebMarkdown may encode a drive separator. Check both the original href and the decoded path.
private val nonRelative = Regex("""^(?:[A-Za-z][A-Za-z0-9+.-]*:|[~\\/?#])""")
internal val documentDrivePath = Regex("""^[A-Za-z]:(?:[/\\]|%5[cC])(?![/\\]|%5[cC])""")

private fun isDocumentPath(path: String, projectFileLinks: Boolean): Boolean {
    val value = path.trimStart()
    return value.isNotEmpty() && !path.any(Char::isISOControl) &&
        (!nonRelative.containsMatchIn(value) || projectFileLinks && documentDrivePath.containsMatchIn(value))
}

internal fun String.asJpegBase64(): String =
    replace('-', '+').replace('_', '/').padEnd((length + 3) / 4 * 4, '=')

data class MarkdownNote(val id: Int, val start: Int, val end: Int, val quote: String)

data class MarkdownSelection(val start: Int, val end: Int, val quote: String, val overlapId: Int? = null) {
    internal companion object {
        fun parse(body: JsonObject): MarkdownSelection? {
            val start = body["start"].int() ?: return null
            val end = body["end"].int() ?: return null
            val quote = body["quote"].string() ?: return null
            if (start < 0 || end <= start || quote.isBlank()) return null
            return MarkdownSelection(start, end, quote, body["overlapId"].int())
        }
    }
}

data class MarkdownAnnotations(
    val enabled: Boolean = false,
    val notes: List<MarkdownNote> = emptyList(),
    val pending: MarkdownSelection? = null,
    val attachment: Boolean = false,
    val totalCount: Int = notes.size,
    val allowsHtmlAnnotations: Boolean = false,
    val htmlCounts: Map<String, Int> = emptyMap(),
    val inlineCounts: Map<String, Int> = emptyMap(),
) {
    internal fun canAdd(quote: String): Boolean {
        val limit = if (attachment) MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET else MAX_ANNOTATIONS
        return notes.size < limit && totalCount < MAX_TOTAL_ANNOTATIONS &&
            quote.codePointCount(0, quote.length) <= MAX_QUOTE_CHARS
    }

    internal fun noteList() = JsonArray(notes.map { note ->
        buildJsonObject {
            put("id", note.id)
            put("start", note.start)
            put("end", note.end)
            put("quote", note.quote)
        }
    })

    internal fun anchor() = pending?.let {
        buildJsonObject {
            put("start", it.start)
            put("end", it.end)
        }
    } ?: JsonNull

    // Preserve selection and the state of interactive cards while editing a note.
    internal fun updateScript(old: MarkdownAnnotations) = buildString {
        if (old.notes != notes) append("AH.setNotes(${noteList()});")
        if (old.pending != pending) append("AH.setPending(${anchor()});")
        if (old.inlineCounts != inlineCounts) append("AH.setInlineBadges(${inlineCounts.json()});")
        if (old.htmlCounts != htmlCounts || old.allowsHtmlAnnotations != allowsHtmlAnnotations) {
            append("AH.setHtmlAnnotationState($allowsHtmlAnnotations, ${htmlCounts.json()});")
        }
    }
}

class WebMarkdownCallbacks(
    val onLink: (LinkAction) -> Unit = {},
    val onOpenInlineAsset: ((LinkAction.LocalFile, JsonObject?) -> Unit)? = null,
    val onExpand: (JsonObject) -> Unit = {},
    val onSelection: (MarkdownSelection?) -> Unit = {},
    val onAddAnnotation: (MarkdownSelection) -> Unit = {},
    val onNoteTap: (Int) -> Unit = {},
    val onNotes: (JsonArray) -> Unit = {},
    val onFind: (JsonObject) -> Unit = {},
    val onSettled: () -> Unit = {},
    val onLog: (String) -> Unit = {},
    /** Resolve relative document links through the owning attachment. Return base64 JPEG or null. */
    val documentThumbnail: suspend (String) -> String? = { null },
    /** Return true once the local cache entry for this authorized image has changed. */
    val loadInlineImage: suspend (String) -> Boolean = { false },
    val onInlineAssetTap: ((action: LinkAction.LocalFile, isDocumentImage: Boolean) -> Unit)? = null,
)

/** One controller per document. Queries issued before the page is ready are replayed on attachment. */
class PageFindController {
    private var owner: View? = null
    private var send: ((JsonObject) -> Unit)? = null
    private var queryCommand: JsonObject? = null
    private var selectionCommand: JsonObject? = null
    private var sequence = 0

    fun findInPage(query: String, caseSensitive: Boolean = false) {
        selectionCommand = null
        queryCommand = buildJsonObject {
            put("type", "ah-html-find")
            put("seq", ++sequence)
            put("query", query)
            put("caseSensitive", caseSensitive)
            put("current", -1)
        }.also { send?.invoke(it) }
    }

    fun selectMatch(index: Int) {
        selectionCommand = buildJsonObject {
            put("type", "ah-html-find-select")
            put("seq", ++sequence)
            put("index", index)
            put("navigate", true)
        }.also { send?.invoke(it) }
    }

    fun clearFind() {
        queryCommand = null
        selectionCommand = null
        send?.invoke(buildJsonObject { put("type", "ah-html-find-clear") })
    }

    internal fun attach(view: View, dispatch: (JsonObject) -> Unit) {
        if (owner === view) return
        owner = view
        send = dispatch
        queryCommand?.let(dispatch)
        selectionCommand?.let(dispatch)
    }

    internal fun detach(view: View) {
        if (owner !== view) return
        owner = null
        send = null
    }
}

internal data class ImageViewport(val top: Int = 0, val bottom: Int = 0)

internal data class MarkdownInput(
    val source: String,
    val options: WebMarkdownOptions,
    val width: Int,
    val dark: Boolean,
    val chinese: Boolean,
    val fontScale: Float = 1f,
) {
    fun sameDocumentAs(other: MarkdownInput): Boolean =
        if (options.agentRefs == other.options.agentRefs) this == other
        else copy(options = options.copy(agentRefs = other.options.agentRefs)) == other

    fun updateAgentRefsScript(): String = "AH.updateAgentRefs(${agentRefsJson()})"

    private fun agentRefsJson(): JsonObject = buildJsonObject {
        for ((key, entry) in options.agentRefs) {
            put(key, buildJsonObject {
                put("agentKind", entry.agentKind)
                put("title", entry.title?.let(::JsonPrimitive) ?: JsonNull)
                put("state", entry.state)
                put("resolvedId", entry.resolvedId?.let(::JsonPrimitive) ?: JsonNull)
                put("ambiguous", entry.ambiguous)
            })
        }
    }

    fun renderScript(render: RenderId, viewport: ImageViewport, annotations: MarkdownAnnotations): String {
        val args = buildJsonObject {
            put("lease", render.lease)
            put("rev", render.rev)
            put("dark", dark)
            put("viewportWidth", width)
            put("viewport", JsonArray(listOf(JsonPrimitive(viewport.top), JsonPrimitive(viewport.bottom))))
            put("blockLimit", BLOCK_LIMIT)
            put("strings", JsonObject((labels(chinese) + options.strings).mapValues { JsonPrimitive(it.value) }))
            put("inlineMap", inlineMap(annotations.inlineCounts))
            put("inlineAutoUpgrade", options.inlineAutoUpgrade)
            put("attachmentLinks", options.attachmentLinks)
            put("projectFileLinks", options.projectFileLinks)
            put("todoRefs", JsonObject(options.todoRefs.mapValues { JsonPrimitive(it.value) }))
            put("agentRefs", agentRefsJson())
            put("tableSurface", options.tableSurface)
            put("notes", annotations.noteList())
            put("pending", annotations.anchor())
            put("allowsHtmlAnnotations", annotations.allowsHtmlAnnotations)
            put("htmlAnnotationCounts", annotations.htmlCounts.json())
        }
        // Set the scale before AH.render measures content. The comma expression yields its options.
        return "AHHost.bind(${render.lease}, ${render.rev}); " +
            "AH.render(${JsonPrimitive(source)}, (AHHost.setFontScale($fontScale), $args))"
    }

    private fun inlineMap(counts: Map<String, Int>) = buildJsonObject {
        for (ref in options.inlineRefs) {
            val thumbnail = ref.asset?.thumb?.asJpegBase64()
            for (key in ref.refKeys) {
                put(key, buildJsonObject {
                    put("status", ref.status.name.lowercase())
                    put("annotationCount", counts[key] ?: 0)
                    ref.asset?.let { asset ->
                        put("assetId", asset.assetId)
                        put("hasThumb", options.assetProvider != null && asset.assetId in options.authorizedAssetIds)
                        thumbnail?.let { put("thumbnail", it) }
                    }
                })
            }
        }
    }
}

private fun Map<String, Int>.json() = JsonObject(mapValues { JsonPrimitive(it.value) })

// render.js supplies English defaults for all other keys.
private fun labels(chinese: Boolean) = if (!chinese) {
    mapOf(
        "copy" to "Copy", "expand" to "Expand", "todoGone" to "Unavailable",
        "agentWorking" to "Working", "agentWaiting" to "Waiting for your reply",
        "agentIdle" to "Idle", "agentEnded" to "Ended",
        "agentGone" to "Session not found", "agentAmbiguous" to "Ambiguous session reference",
    )
} else {
    mapOf(
        "copy" to "复制", "imageUnavailable" to "无法显示图片", "wrap" to "换行", "card" to "卡片",
        "table" to "表格", "expand" to "展开", "code" to "代码", "showSource" to "显示 Mermaid 源码",
        "showDiagram" to "显示图表", "drawing" to "正在绘制图表…", "retry" to "重试",
        "tooMany" to "图表数量已达上限，显示源码", "tooLarge" to "图表过大，显示源码",
        "failed" to "无法绘制图表，显示源码", "unavailable" to "此处无法绘制图表，显示源码",
        "htmlPreview" to "HTML 预览", "annotateHtml" to "添加附注", "previewHtml" to "预览 HTML",
        "showHtmlSource" to "显示 HTML 源码", "showHtmlPreview" to "显示 HTML 预览",
        "htmlTooLarge" to "HTML 预览超过 256 KB，显示源码", "htmlTooMany" to "自动预览已达上限，点按预览",
        "todoPending" to "待办", "todoClaimed" to "进行中", "todoWaiting" to "等待你回复",
        "todoDone" to "已完成", "todoGone" to "不可用",
        "agentWorking" to "工作中", "agentWaiting" to "等待你回复", "agentIdle" to "空闲",
        "agentEnded" to "已结束", "agentGone" to "未找到该会话", "agentAmbiguous" to "会话引用有歧义",
    )
}

private enum class WebPhase { Loading, Shown, Failed }

internal object WebHeights {
    const val PLACEHOLDER_DP = 24
    private const val CAPACITY = 200
    private data class Key(val sourceHash: Int, val widthDp: Int, val fontScalePercent: Int)
    private val heights = LinkedHashMap<Key, Int>(CAPACITY, 0.75f, true)

    private fun key(source: String, widthDp: Int, fontScale: Float) =
        Key(source.hashCode(), widthDp, (fontScale * 100).roundToInt())

    fun get(source: String, widthDp: Int, fontScale: Float): Int? {
        val key = key(source, widthDp, fontScale)
        return heights[key] ?: heights.keys.lastOrNull { it.sourceHash == key.sourceHash }?.let(heights::get)
    }

    // A previous width or font scale is useful for initial sizing, but cannot reserve space for a diagram.
    fun mermaidHeightFloor(input: MarkdownInput): Int {
        if ("```mermaid" !in input.source) return 0
        return heights[key(input.source, input.width, input.fontScale)] ?: 0
    }

    fun put(height: Int, source: String, widthDp: Int, fontScale: Float) {
        heights[key(source, widthDp, fontScale)] = height
        if (heights.size > CAPACITY) heights.remove(heights.keys.first())
    }

    /** Heuristic height for uncached Markdown so Chromium allocates a realistic surface before settling. */
    fun estimateDp(source: String): Int {
        var dp = 44
        val lines = source.lines()
        dp += lines.count { it.isNotBlank() } * 20
        if ("```mermaid" in source) dp += 180
        if ("```html" in source) dp += 150
        if (lines.any { it.trimStart().startsWith("|") }) dp += 80
        return dp.coerceIn(96, 420)
    }
}

@Composable
fun WebMarkdownView(
    source: String,
    modifier: Modifier = Modifier,
    options: WebMarkdownOptions = WebMarkdownOptions(),
    annotations: MarkdownAnnotations = MarkdownAnnotations(),
    callbacks: WebMarkdownCallbacks = WebMarkdownCallbacks(),
    findController: PageFindController? = null,
    dark: Boolean = isSystemInDarkTheme(),
) {
    var phase by remember(source) { mutableStateOf(if (supportsWebBridge()) WebPhase.Loading else WebPhase.Failed) }
    if (phase == WebPhase.Failed) {
        NativeMarkdownView(source, modifier, options, callbacks)
        return
    }
    key(source) {
        val chinese = LocalConfiguration.current.locales[0].language == "zh"
        val fontScale = LocalConfiguration.current.fontScale
        val density = LocalDensity.current.density
        val localizedAgentStrings = mapOf(
            "agentWorking" to stringResource(R.string.agent_ref_working),
            "agentWaiting" to stringResource(R.string.agent_ref_waiting),
            "agentIdle" to stringResource(R.string.agent_ref_idle),
            "agentEnded" to stringResource(R.string.agent_ref_ended),
            "agentGone" to stringResource(R.string.agent_ref_gone),
            "agentAmbiguous" to stringResource(R.string.agent_ref_ambiguous),
        )
        val resolvedOptions = remember(options, localizedAgentStrings) {
            options.copy(strings = localizedAgentStrings + options.strings)
        }
        var viewport by remember { mutableStateOf(ImageViewport()) }
        var impatient by remember { mutableStateOf(false) }
        var animateHeight by remember { mutableStateOf(false) }
        LaunchedEffect(phase) {
            if (phase == WebPhase.Loading) {
                delay(600)
                impatient = true
            } else {
                // Commit the settled height before animating subsequent changes.
                withFrameNanos { animateHeight = true }
            }
        }
        val opacityState = animateFloatAsState(
            targetValue = if (phase == WebPhase.Loading) 0f else 1f,
            animationSpec = tween(120, easing = FastOutSlowInEasing),
            label = "Markdown reveal",
        )
        BoxWithConstraints(modifier.fillMaxWidth()) {
            val widthDp = maxWidth.value.roundToInt()
            var height by remember(widthDp, fontScale) {
                mutableIntStateOf(WebHeights.get(source, widthDp, fontScale) ?: WebHeights.estimateDp(source))
            }
            val animatedHeightState = animateDpAsState(
                targetValue = height.dp,
                animationSpec = tween(200, easing = FastOutSlowInEasing),
                label = "Markdown height",
            )
            AndroidView<View>(
                modifier = Modifier
                    .fillMaxWidth()
                    // Read animated height and reveal opacity in layout/draw phases so the reveal
                    // and diagram resizes never recompose WebMarkdownView or re-invoke AndroidView.update.
                    .layout { measurable, constraints ->
                        val targetDp = if (animateHeight) animatedHeightState.value else height.dp
                        val px = targetDp.roundToPx().coerceIn(constraints.minHeight, constraints.maxHeight)
                        val placeable = measurable.measure(constraints.copy(minHeight = px, maxHeight = px))
                        layout(placeable.width, placeable.height) { placeable.placeRelative(0, 0) }
                    }
                    .graphicsLayer { alpha = opacityState.value }
                    .onGloballyPositioned { layout ->
                        if (options.attachmentLinks || options.projectFileLinks) {
                            val bounds = layout.boundsInWindow()
                            val origin = layout.positionInWindow().y
                            val next = ImageViewport(
                                ((bounds.top - origin) / density).roundToInt(),
                                ((bounds.bottom - origin) / density).roundToInt(),
                            )
                            if (next != viewport) viewport = next
                        }
                    },
                factory = { context -> WebViewPool.acquire(context) ?: View(context).also { phase = WebPhase.Failed } },
                onRelease = { if (it is MarkdownPage) WebViewPool.release(it) },
                update = { view ->
                    if (view is MarkdownPage) {
                        view.update(
                            MarkdownInput(source, resolvedOptions, widthDp, dark, chinese, fontScale),
                            annotations, viewport, findController, callbacks,
                            height = { measured, settled ->
                                // Commit the first layout while transparent and animate later diagram and image resizes.
                                height = measured
                                if (settled) {
                                    WebHeights.put(measured, source, widthDp, fontScale)
                                    if (phase == WebPhase.Loading) phase = WebPhase.Shown
                                }
                            },
                            fallback = { phase = WebPhase.Failed },
                        )
                    }
                },
            )
            if (phase == WebPhase.Loading && impatient) {
                CircularProgressIndicator(
                    modifier = Modifier.align(Alignment.TopStart).size(16.dp),
                    strokeWidth = 2.dp,
                )
            }
        }
    }
}

@Composable
private fun NativeMarkdownView(
    source: String,
    modifier: Modifier,
    options: WebMarkdownOptions,
    callbacks: WebMarkdownCallbacks,
) {
    val blocks = remember(source) { NativeMarkdown.parse(source) }
    val accent = MaterialTheme.colorScheme.primary
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val text = buildNativeMarkdownText(blocks, accent, muted, options.agentRefs, options.todoRefs) { href ->
        callbacks.onLink(options.classifyInlineLink(href))
    }
    SelectionContainer(modifier.fillMaxWidth()) { Text(text, style = MaterialTheme.typography.bodyLarge) }
    LaunchedEffect(Unit) { callbacks.onSettled() }
}

internal fun buildNativeMarkdownText(
    source: String,
    accent: Color,
    muted: Color,
    agentRefs: Map<String, AgentRefRenderEntry> = emptyMap(),
    todoRefs: Map<String, String> = emptyMap(),
    onLink: (String) -> Unit,
): AnnotatedString = buildNativeMarkdownText(
    blocks = NativeMarkdown.parse(source),
    accent = accent,
    muted = muted,
    agentRefs = agentRefs,
    todoRefs = todoRefs,
    onLink = onLink,
)

internal fun buildNativeMarkdownText(
    blocks: List<MarkdownBlock>,
    accent: Color,
    muted: Color,
    agentRefs: Map<String, AgentRefRenderEntry> = emptyMap(),
    todoRefs: Map<String, String> = emptyMap(),
    onLink: (String) -> Unit,
): AnnotatedString = buildAnnotatedString {
    appendBlocks(blocks, accent, muted, agentRefs, todoRefs, onLink)
}

private fun AnnotatedString.Builder.appendBlocks(
    blocks: List<MarkdownBlock>,
    accent: Color,
    muted: Color,
    agentRefs: Map<String, AgentRefRenderEntry>,
    todoRefs: Map<String, String>,
    link: (String) -> Unit,
) {
    fun inline(nodes: Inlines) {
        for (node in nodes) {
            when (node) {
                is MarkdownInline.Text -> append(node.text)
                is MarkdownInline.Image -> append(node.alt)
                is MarkdownInline.Code -> withStyle(monospace) { append(node.text) }
                is MarkdownInline.Strong -> withStyle(bold) { inline(node.content) }
                is MarkdownInline.Emphasis -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inline(node.content) }
                is MarkdownInline.Strike -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                    inline(node.content)
                }
                is MarkdownInline.Link -> {
                    val agentTarget = AgentRefs.parseHref(node.href)
                    val todoId = if (agentTarget == null) TodoRefs.idOfHref(node.href) else null
                    when {
                        agentTarget != null -> {
                            val entry = agentRefs[agentTarget.key]
                            val liveTitle = entry?.takeIf { !it.ambiguous }?.title?.takeIf { it.isNotBlank() }
                            val clickable = entry != null && entry.state != "gone" && !entry.ambiguous && !entry.resolvedId.isNullOrBlank()
                            val style = when {
                                !clickable -> SpanStyle(color = muted, background = muted.copy(alpha = 0.08f))
                                entry?.state == "ended" -> SpanStyle(
                                    color = muted,
                                    background = muted.copy(alpha = 0.10f),
                                    textDecoration = TextDecoration.Underline,
                                )
                                else -> SpanStyle(
                                    color = accent,
                                    background = accent.copy(alpha = 0.10f),
                                    fontWeight = FontWeight.Medium,
                                    textDecoration = TextDecoration.Underline,
                                )
                            }
                            withLink(LinkAnnotation.Clickable(node.href) { link(node.href) }) {
                                withStyle(style) {
                                    if (liveTitle != null) append(liveTitle)
                                    else inline(node.label)
                                }
                            }
                        }
                        todoId != null -> {
                            val todoState = todoRefs[todoId]
                            val mutedTodo = todoState == "done" || todoState == "gone"
                            val tint = if (mutedTodo) muted else accent
                            val style = SpanStyle(
                                color = tint,
                                background = tint.copy(alpha = 0.10f),
                                fontWeight = if (mutedTodo) null else FontWeight.Medium,
                                textDecoration = TextDecoration.Underline,
                            )
                            withLink(LinkAnnotation.Clickable(node.href) { link(node.href) }) {
                                withStyle(style) { inline(node.label) }
                            }
                        }
                        else -> withLink(LinkAnnotation.Clickable(node.href) { link(node.href) }) {
                            withStyle(SpanStyle(color = accent, textDecoration = TextDecoration.Underline)) { inline(node.label) }
                        }
                    }
                }
            }
        }
    }
    blocks.forEachIndexed { index, block ->
        if (index > 0) append("\n\n")
        when (block) {
            is MarkdownBlock.Heading -> withStyle(bold.copy(fontSize = (1.65f - block.level * 0.1f).em)) {
                inline(block.content)
            }
            is MarkdownBlock.Paragraph -> inline(block.content)
            is MarkdownBlock.Code -> withStyle(monospace) { append(block.text) }
            is MarkdownBlock.Image -> append(block.alt.ifBlank { block.source })
            MarkdownBlock.Rule -> append("────────")
            is MarkdownBlock.Quote -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                append("│ ")
                appendBlocks(block.blocks, accent, muted, agentRefs, todoRefs, link)
            }
            is MarkdownBlock.ListBlock -> block.items.forEachIndexed { number, item ->
                if (number > 0) append("\n")
                append(when (item.checked) {
                    true -> "☑ "
                    false -> "☐ "
                    null -> if (block.ordered) "${block.start + number}. " else "• "
                })
                appendBlocks(item.blocks, accent, muted, agentRefs, todoRefs, link)
            }
            is MarkdownBlock.Table -> (listOf(block.header) + block.rows).forEachIndexed { row, cells ->
                if (row > 0) append("\n")
                withStyle(if (row == 0) bold else monospace) {
                    cells.forEachIndexed { col, cell ->
                        if (col > 0) append("  │  ")
                        inline(cell)
                    }
                }
            }
        }
    }
}

private val bold = SpanStyle(fontWeight = FontWeight.Bold)
private val monospace = SpanStyle(fontFamily = FontFamily.Monospace)
