package com.naituw.humaninloop.android.ui.request

import android.content.Intent
import android.graphics.ImageDecoder
import android.net.Uri
import android.text.format.Formatter
import android.util.LruCache
import android.widget.Toast
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Article
import androidx.compose.material.icons.automirrored.rounded.InsertDriveFile
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.compose.AsyncImage
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.sniffImageMime
import com.naituw.humaninloop.android.ui.common.TonalAttachmentTile
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.ui.theme.LocalMessageSurfaceColor
import com.naituw.humaninloop.android.ui.theme.toCssRgb
import com.naituw.humaninloop.android.webview.*
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.LocalPreviewTarget
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.messageAreaText
import com.naituw.humaninloop.markdown.*
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.DraftAttachment
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import java.nio.ByteBuffer

internal data class LazyDocImage(
    val parentAssetId: String,
    val refKey: String,
    val displayName: String,
    val readOnly: Boolean,
)

internal data class Document(
    val name: String,
    val target: AttachmentAnnotationTarget? = null,
    val asset: AssetRef? = null,
    val reply: DraftAttachment? = null,
    val source: String? = null,
    val html: Boolean = false,
    val selection: JsonObject? = null,
    val elementTool: Boolean = false,
    val lines: LongRange? = null,
    val jumpIndex: Int? = null,
    val marks: List<ImageMark> = emptyList(),
    val lazyDocImage: LazyDocImage? = null,
) {
    val isImage get() = asset?.isImage ?: reply?.isImage ?: (lazyDocImage != null)
    val mime get() = asset?.mime ?: reply?.mime ?: when {
        lazyDocImage != null -> "image/*"
        html -> "text/html"
        else -> "text/plain"
    }
    val isRasterImage get() = isImage && mime != "image/svg+xml"
}

internal val AssetRef.isRasterImage get() = isImage && mime != "image/svg+xml"

internal fun AssetRef.document(readOnly: Boolean, marks: List<ImageMark> = emptyList()): Document {
    val target = if (readOnly) null else AttachmentAnnotationTarget.Attachment(assetId = assetId, name = name)
    return Document(name, target, asset = this, marks = marks)
}

internal class AttachmentBrowser(
    val editor: RequestEditor,
    val request: RequestView,
    val scope: CoroutineScope,
    val onOpenTodo: (String) -> Unit,
    val onOpenAgent: (AgentKey) -> Unit,
    private val editable: () -> Boolean,
    val historyRequestId: String? = null,
    val historyMarks: () -> Map<String, List<ImageMark>> = { emptyMap() },
    val historyLiveFallback: (String) -> AssetRef? = { null },
) {
    private val parents = mutableStateListOf<Pair<List<Document>, Int>>()
    val depth get() = parents.size
    var gallery by mutableStateOf(emptyList<Document>())
        private set
    var current by mutableIntStateOf(0)
    var external by mutableStateOf<String?>(null)
    var localPreviewConfirm by mutableStateOf<Pair<String, LocalPreviewTarget>?>(null)
    var activeLocalPreview by mutableStateOf<LocalPreviewTarget?>(null)
    val canAnnotate get() = editable()
    private val known = mutableMapOf<AttachmentAnnotationTarget, Document>()
    private val macId get() = editor.key.macId

    fun remember(document: Document) {
        document.target?.let { known[it] = document }
    }

    fun open(document: Document, all: List<Document> = listOf(document)) {
        if (gallery.isNotEmpty()) parents.add(gallery to current)
        remember(document)
        gallery = if (document.isRasterImage) all.filter { it.isRasterImage } else listOf(document)
        current = gallery.indexOf(document).coerceAtLeast(0)
    }

    fun back() {
        val parent = parents.removeLastOrNull()
        gallery = parent?.first.orEmpty()
        current = parent?.second ?: 0
    }

    fun jump(group: AttachmentAnnotationGroup, index: Int) {
        val target = group.target
        val doc = known[target] ?: when (target) {
            is AttachmentAnnotationTarget.Attachment -> {
                val asset = (request.ask?.message?.files.orEmpty() + request.inlineAssets.mapNotNull { it.asset })
                    .find { it.assetId == target.assetId }
                asset?.let { Document(it.name, target, asset = it) }
            }
            is AttachmentAnnotationTarget.ReplyImage -> editor.attachments.find { it.localName == target.imageId }
                ?.let { Document(it.name, target, reply = it) }
            is AttachmentAnnotationTarget.InlineHtml -> NativeMarkdown.parse(request.ask?.messageAreaText.orEmpty())
                .filterIsInstance<MarkdownBlock.Code>().filter {
                    it.directive == FenceDirective.HTML_AUTO || it.directive == FenceDirective.HTML_MANUAL
                }.getOrNull(target.blockIndex)?.let {
                    val name = target.label ?: editor.context.getString(R.string.history_html_block, target.blockIndex + 1)
                    Document(name, target, source = it.text, html = true)
                }
            is AttachmentAnnotationTarget.LinkedFile -> null
        }
        if (doc == null) notice(R.string.annotation_open_original)
        else open(doc.copy(jumpIndex = index, selection = null, elementTool = false))
    }

    fun notice(@StringRes text: Int) = Toast.makeText(editor.context, text, Toast.LENGTH_SHORT).show()

    fun link(
        action: LinkAction, refs: List<InlineAssetRef>, parent: Document?, readOnly: Boolean,
        docLinks: DocumentLinks, cachedDocImages: MutableMap<String, AssetRef>, isDocumentImage: Boolean = false,
        agentRefs: Map<String, AgentRefRenderEntry> = emptyMap(),
    ) {
        when (action) {
            is LinkAction.TodoRef -> {
                parents.clear()
                gallery = emptyList()
                onOpenTodo(action.id)
            }
            is LinkAction.AgentRef -> when (val decision = AgentRefResolver.decideTap(agentRefs[action.key])) {
                is AgentRefTapDecision.OpenAgent -> {
                    parents.clear()
                    gallery = emptyList()
                    onOpenAgent(AgentKey(macId, decision.resolvedId))
                }
                AgentRefTapDecision.Ambiguous -> notice(R.string.agent_ref_ambiguous)
                AgentRefTapDecision.Gone -> notice(R.string.agent_ref_gone)
            }
            is LinkAction.ExternalWeb -> external = action.url
            is LinkAction.Localhost -> {
                val target = LocalPreviewTarget.parse(action.url)
                if (target != null) localPreviewConfirm = action.url to target
                else notice(R.string.attachment_localhost)
            }
            is LinkAction.Rejected -> notice(R.string.attachment_invalid_link)
            is LinkAction.LocalFile -> scope.launchUi(editor.context) {
                val ref = refs.find { action.refKey in it.refKeys }
                val parentId = parent?.asset?.assetId
                val file = when {
                    parentId != null -> cachedDocImages[action.refKey] ?: run {
                        val image = action.refKey in docLinks.imageRefKeys
                        val link = action.refKey in docLinks.linkRefKeys
                        val wantImage = isDocumentImage || (image && !link)
                        val resolved = editor.backend.fetchAttachmentLink(macId, parentId, action.refKey, image = wantImage)
                            ?: if (image && link) {
                                editor.backend.fetchAttachmentLink(macId, parentId, action.refKey, image = !wantImage)
                            } else null
                        if (resolved?.isImage == true) cachedDocImages[action.refKey] = resolved
                        resolved
                    }
                    readOnly -> ref?.asset
                    else -> editor.backend.fetchInlineAssetLink(macId, request.id, action.refKey)
                }
                if (parent != null && gallery.getOrNull(current) != parent) return@launchUi
                if (file == null) {
                    notice(when (ref?.status) {
                        InlineAssetStatus.DIRECTORY -> R.string.attachment_folder
                        InlineAssetStatus.TOO_LARGE -> R.string.attachment_too_large
                        else -> R.string.attachment_unavailable
                    })
                } else {
                    val line = action.lineStart
                    val marksByAsset = if (readOnly) historyMarks() else emptyMap()
                    val doc = file.document(readOnly, marks = marksByAsset[file.assetId].orEmpty())
                    if (doc.isRasterImage) {
                        val allImageDocs = if (parentId != null) {
                            val seenAssets = mutableSetOf<String>()
                            val ordered = mutableListOf<Document>()
                            for (key in docLinks.imageRefKeys) {
                                val cached = cachedDocImages[key]
                                if (cached != null) {
                                    if (cached.isRasterImage && !cached.gone && !cached.tooLarge && seenAssets.add(cached.assetId)) {
                                        ordered.add(
                                            if (cached.assetId == file.assetId) doc
                                            else cached.document(readOnly, marks = marksByAsset[cached.assetId].orEmpty()),
                                        )
                                    }
                                } else {
                                    val displayName = docLinks.imageDisplayNames[key]
                                        ?: editor.context.getString(R.string.history_attachment)
                                    ordered.add(
                                        Document(
                                            name = displayName,
                                            lazyDocImage = LazyDocImage(parentId, key, displayName, readOnly),
                                        ),
                                    )
                                }
                            }
                            if (seenAssets.add(file.assetId)) ordered.add(doc)
                            ordered
                        } else {
                            val requestFiles = if (readOnly) emptyList() else request.ask?.message?.files.orEmpty()
                            val available = refs.mapNotNull { it.asset } + requestFiles
                            (available.filter { it.isRasterImage && !it.gone && !it.tooLarge } + file)
                                .distinctBy { it.assetId }
                                .map {
                                    if (it.assetId == file.assetId) doc
                                    else it.document(readOnly, marks = marksByAsset[it.assetId].orEmpty())
                                }
                        }
                        open(doc, allImageDocs)
                    } else {
                        open(doc.copy(lines = line?.let { it..(action.lineEnd ?: it) }))
                    }
                }
            }
        }
    }
}

@Composable
internal fun AttachmentDialogs(browser: AttachmentBrowser, mac: MacRuntimeState) {
    if (browser.gallery.isNotEmpty()) AttachmentViewerSheet(browser, mac)
    browser.activeLocalPreview?.let { target ->
        LocalPreviewDialog(target = target, mac = mac, backend = browser.editor.backend) {
            browser.activeLocalPreview = null
        }
    }
    browser.localPreviewConfirm?.let { (rawUrl, target) ->
        AlertDialog(
            onDismissRequest = { browser.localPreviewConfirm = null },
            title = { Text(stringResource(R.string.local_preview_open_port_title, target.port, mac.displayName)) },
            text = { Text(rawUrl) },
            dismissButton = {
                TextButton(onClick = { browser.localPreviewConfirm = null }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    browser.localPreviewConfirm = null
                    browser.activeLocalPreview = target
                }) { Text(stringResource(R.string.action_open)) }
            },
        )
    }
    browser.external?.let { url ->
        val context = LocalContext.current
        AlertDialog(onDismissRequest = { browser.external = null }, title = { Text(stringResource(R.string.attachment_open_browser)) },
            text = { Text(url) }, dismissButton = {
                TextButton(onClick = { browser.external = null }) { Text(stringResource(R.string.action_cancel)) }
            }, confirmButton = {
                TextButton(onClick = {
                    browser.external = null
                    browser.scope.launchUi(context) {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE))
                    }
                }) { Text(stringResource(R.string.action_open)) }
            })
    }
}

internal data class DocumentLinks(
    val refs: List<InlineAssetRef>,
    val imageRefKeys: Set<String>,
    val linkRefKeys: Set<String>,
    val imageDisplayNames: Map<String, String> = emptyMap(),
)

private val nonLocalDocumentImage = Regex("""^(?:[a-z][a-z\d+.-]*:|[~\\?#]|//)""", RegexOption.IGNORE_CASE)
private val fenceLinePattern = Regex("""^[ ]{0,3}(`{3,}|~{3,})""")
private val refDefinitionPattern = Regex("""^[ ]{0,3}\[([^\]]+)\]:[ \t]*<?([^\s>]+)>?""")
private val refImageInTextPattern = Regex("""!\[([^\]]*)\](?:\[([^\]]*)\])?(?!\()""")

private fun isLocalDocumentImagePath(href: String, projectFileLinks: Boolean): Boolean {
    val trimmed = href.trim()
    return trimmed.isNotEmpty() &&
        (!nonLocalDocumentImage.containsMatchIn(trimmed) || projectFileLinks && documentDrivePath.containsMatchIn(trimmed))
}

// The host resolves only links that appear in this document.
internal fun documentRefs(source: String, projectFileLinks: Boolean): DocumentLinks {
    val parsed = NativeMarkdown.parse(source)
    val definitions = buildMap {
        var openFenceChar: Char? = null
        var openFenceLen = 0
        for (line in source.lines()) {
            val fence = fenceLinePattern.find(line)?.groupValues?.get(1)
            if (fence != null) {
                if (openFenceChar == null) {
                    openFenceChar = fence[0]
                    openFenceLen = fence.length
                } else if (fence[0] == openFenceChar && fence.length >= openFenceLen && line.trim().all { it == openFenceChar }) {
                    openFenceChar = null
                }
                continue
            }
            if (openFenceChar != null) continue
            refDefinitionPattern.find(line)?.let { match ->
                putIfAbsent(match.groupValues[1].trim().lowercase(), match.groupValues[2])
            }
        }
    }
    val keys = linkedSetOf<String>()
    val images = linkedSetOf<String>()
    val links = mutableSetOf<String>()
    val names = mutableMapOf<String, String>()
    fun addLink(href: String) {
        val key = InlineRefKey.normalize(href)?.refKey ?: return
        keys.add(key)
        links.add(key)
    }
    fun addImage(href: String) {
        if (!isLocalDocumentImagePath(href, projectFileLinks)) return
        val ref = InlineRefKey.normalize(href) ?: return
        keys.add(ref.refKey)
        images.add(ref.refKey)
        names.putIfAbsent(ref.refKey, ref.canonical.substringAfterLast('/').substringAfterLast('\\').ifBlank { ref.canonical })
    }
    fun inline(nodes: Inlines) {
        val pendingText = StringBuilder()
        fun flushText() {
            if (pendingText.isEmpty()) return
            val text = pendingText.toString()
            pendingText.setLength(0)
            if (definitions.isNotEmpty() && "![" in text) {
                refImageInTextPattern.findAll(text).forEach { match ->
                    val label = match.groupValues[2].ifEmpty { match.groupValues[1] }.trim().lowercase()
                    definitions[label]?.let(::addImage)
                }
            }
        }
        nodes.forEach { node ->
            if (node is MarkdownInline.Text) {
                pendingText.append(node.text)
            } else {
                flushText()
                when (node) {
                    is MarkdownInline.Link -> {
                        addLink(node.href)
                        inline(node.label)
                    }
                    is MarkdownInline.Image -> addImage(node.source)
                    is MarkdownInline.Strong -> inline(node.content)
                    is MarkdownInline.Emphasis -> inline(node.content)
                    is MarkdownInline.Strike -> inline(node.content)
                    else -> Unit
                }
            }
        }
        flushText()
    }
    fun visit(blocks: List<MarkdownBlock>) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> inline(block.content)
                is MarkdownBlock.Paragraph -> inline(block.content)
                is MarkdownBlock.ListBlock -> block.items.forEach { visit(it.blocks) }
                is MarkdownBlock.Quote -> visit(block.blocks)
                is MarkdownBlock.Table -> (block.header + block.rows.flatten()).forEach(::inline)
                is MarkdownBlock.Image -> addImage(block.source)
                else -> Unit
            }
        }
    }
    visit(parsed)
    return DocumentLinks(keys.map { InlineAssetRef(listOf(it), InlineAssetStatus.FILE) }, images, links, names)
}

private suspend fun canDecodeRaster(bytes: ByteArray, mime: String): Boolean {
    if (bytes.isEmpty()) return false
    if (mime == "image/svg+xml") return true
    return withContext(Dispatchers.IO) {
        try {
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(bytes))) { decoder, _, _ ->
                decoder.setTargetSize(16, 16)
            }.recycle()
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            false
        }
    }
}

private class InlineImages(private val refs: List<InlineAssetRef>) : InlineAssetProvider {
    private val data = object : LruCache<String, Pair<String, ByteArray>>(2 * MAX_ASSET_BYTES) {
        override fun sizeOf(key: String, value: Pair<String, ByteArray>) = value.second.size
    }
    override fun open(assetId: String) = data[assetId]?.let { InlineImage(it.first, it.second.inputStream()) }

    suspend fun load(id: String, editor: RequestEditor): Boolean {
        val file = refs.firstNotNullOfOrNull { it.asset?.takeIf { asset -> asset.assetId == id } } ?: return false
        suspend fun fetchAndVerify(variant: String?): Pair<String, ByteArray>? {
            val bytes = try {
                editor.backend.fetchAsset(editor.key.macId, id, variant)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                return null
            }
            val mime = sniffImageMime(bytes, file.mime)
            return if (canDecodeRaster(bytes, mime)) mime to bytes else null
        }
        val decoded = if (file.preview) fetchAndVerify("preview") ?: fetchAndVerify(null) else fetchAndVerify(null)
        if (decoded == null) return false
        data.put(id, decoded)
        return true
    }
}

private val EMPTY_DOCUMENT_LINKS = DocumentLinks(emptyList(), emptySet(), emptySet())

@Composable
internal fun rememberLiveAgentRefs(
    controller: AppController,
    mac: MacRuntimeState,
    refs: List<RefView>,
    source: String,
): Map<String, AgentRefRenderEntry> {
    val agentSidecars = remember(refs) { refs.filter { it.kind == "agent" } }
    val sourceTargets = remember(source) { AgentRefs.find(source).map { it.target } }
    if (agentSidecars.isEmpty() && sourceTargets.isEmpty()) return emptyMap()
    val initial = remember(controller, mac.macId, agentSidecars, sourceTargets) {
        val snapshot = controller.state.value
        val online = snapshot.macs[mac.macId]?.online ?: mac.online
        AgentRefResolver.merge(agentSidecars, snapshot.agents[mac.macId].orEmpty(), online, sourceTargets)
    }
    val flow = remember(controller, mac.macId, agentSidecars, sourceTargets) {
        controller.state
            .map { engineState ->
                val online = engineState.macs[mac.macId]?.online ?: false
                AgentRefResolver.merge(agentSidecars, engineState.agents[mac.macId].orEmpty(), online, sourceTargets)
            }
            .distinctUntilChanged()
    }
    val live by flow.collectAsState(initial = initial)
    return live
}

/**
 * Lightweight native Markdown text for question headings and compact summaries: renders inline
 * formatting, live-updated `agent-ref` and `todo-ref` links routed through [AttachmentBrowser] and
 * [LinkPolicy], participates in [PageSearch], and works cleanly inside [SelectionContainer].
 */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun InlineMarkdownText(
    source: String,
    browser: AttachmentBrowser,
    mac: MacRuntimeState,
    inlineAssets: List<InlineAssetRef> = emptyList(),
    refs: List<RefView> = emptyList(),
    readOnly: Boolean = false,
    modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodyMedium,
    color: Color = Color.Unspecified,
) {
    val editor = browser.editor
    val blocks = remember(source) { NativeMarkdown.parse(source) }
    val agentRefs = rememberLiveAgentRefs(editor.controller, mac, refs, source)
    val todoRefs = remember(refs) { refs.filter { it.kind == "todo" }.associate { it.id to it.state } }
    val allowedRefKeys = remember(inlineAssets) { inlineAssets.flatMap { it.refKeys }.toSet() }
    val resolvedDocImages = remember(source) { mutableMapOf<String, AssetRef>() }
    val accent = MaterialTheme.colorScheme.primary
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val currentBrowser by rememberUpdatedState(browser)
    val currentInlineAssets by rememberUpdatedState(inlineAssets)
    val currentAgentRefs by rememberUpdatedState(agentRefs)
    val currentAllowedRefKeys by rememberUpdatedState(allowedRefKeys)
    val currentReadOnly by rememberUpdatedState(readOnly)
    val annotated = remember(blocks, accent, muted, agentRefs, todoRefs) {
        buildNativeMarkdownText(blocks, accent, muted, agentRefs, todoRefs) { href ->
            val action = LinkPolicy.classify(href, currentAllowedRefKeys)
            currentBrowser.link(
                action = action,
                refs = currentInlineAssets,
                parent = null,
                readOnly = currentReadOnly,
                docLinks = EMPTY_DOCUMENT_LINKS,
                cachedDocImages = resolvedDocImages,
                agentRefs = currentAgentRefs,
            )
        }
    }
    val (part, hits, active) = nativeMatches(annotated.text)
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    LaunchedEffect(active, hits, layout) {
        val offset = hits.getOrNull(active)?.first ?: return@LaunchedEffect
        val result = layout?.takeIf { it.layoutInput.text.text == annotated.text } ?: return@LaunchedEffect
        part.bring.bringIntoView(result.getBoundingBox(offset))
    }
    Text(
        text = highlightMatches(annotated, hits, active),
        modifier = modifier.bringIntoViewRequester(part.bring),
        style = style,
        color = color,
        onTextLayout = { layout = it },
    )
}

@Composable
internal fun RequestMarkdown(
    source: String, browser: AttachmentBrowser, mac: MacRuntimeState,
    inlineAssets: List<InlineAssetRef> = emptyList(), refs: List<RefView> = emptyList(),
    message: Boolean = false, parent: Document? = null, readOnly: Boolean = false,
    onSettled: () -> Unit = {},
) {
    val editor = browser.editor
    val canEdit = !readOnly && browser.canAnnotate
    val target = parent?.target
    val attachment = parent != null
    val links = attachment && mac.caps.attachmentLinks && parent?.asset != null
    val projectFileLinks = !attachment || parent?.asset?.projectFileLinks == true
    val docLinks = remember(source, links, projectFileLinks) {
        if (links) documentRefs(source, projectFileLinks) else EMPTY_DOCUMENT_LINKS
    }
    val resolvedDocImages = remember(parent?.asset?.assetId, source) { mutableMapOf<String, AssetRef>() }
    val assets = if (links && projectFileLinks) docLinks.refs else inlineAssets
    val images = remember(assets) { InlineImages(assets) }
    val tableSurface = LocalMessageSurfaceColor.current?.toCssRgb().orEmpty()
    val agentRefs = rememberLiveAgentRefs(editor.controller, mac, refs, source)
    val options = remember(assets, refs, agentRefs, links, parent, tableSurface) {
        WebMarkdownOptions(inlineRefs = assets, assetProvider = images, inlineAutoUpgrade = true,
            attachmentLinks = links, projectFileLinks = projectFileLinks,
            todoRefs = refs.filter { it.kind == "todo" }.associate { it.id to it.state },
            agentRefs = agentRefs,
            tableSurface = tableSurface)
    }
    val textGroup = target?.let { editor.group(it) } as? AttachmentAnnotationGroup.Text
    val notes = when {
        message -> editor.draft.annotations.map { MarkdownNote(it.id, it.start, it.end, it.quote) }
        textGroup != null -> textGroup.entries.mapIndexedNotNull { i, e ->
            if (e.viewMode != TextAnnotationViewMode.RENDERED) null
            else MarkdownNote(i + 1, e.start ?: 0, e.end ?: 0, e.quote)
        }
        else -> emptyList()
    }
    val htmlCounts = mutableMapOf<String, Int>()
    val inlineCounts = mutableMapOf<String, Int>()
    if (message) editor.draft.attachmentAnnotations.forEach { group ->
        when (val item = group.target) {
            is AttachmentAnnotationTarget.InlineHtml -> htmlCounts[item.blockIndex.toString()] = group.count
            is AttachmentAnnotationTarget.Attachment -> assets.find { it.asset?.assetId == item.assetId }
                ?.refKeys?.forEach { inlineCounts[it] = group.count }
            else -> Unit
        }
    }
    var pending by remember { mutableStateOf<MarkdownSelection?>(null) }
    val find = rememberWebSearch()
    val enabled = canEdit && if (attachment) {
        mac.caps.attachmentAnnotations && target != null && (textGroup?.count ?: 0) < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET
    } else message && mac.caps.annotations
    WebMarkdownView(source, find.modifier, options,
        annotations = MarkdownAnnotations(enabled, notes, pending, attachment, editor.draft.annotationCount,
            canEdit && message && mac.caps.htmlAnnotations, htmlCounts, inlineCounts),
        callbacks = WebMarkdownCallbacks(
            onLink = { browser.link(it, assets, parent, readOnly, docLinks, resolvedDocImages, agentRefs = agentRefs) },
            onInlineAssetTap = { action, isDocImage ->
                browser.link(action, assets, parent, readOnly, isDocumentImage = isDocImage,
                    docLinks = docLinks, cachedDocImages = resolvedDocImages, agentRefs = agentRefs)
            },
            onSettled = onSettled, onFind = find.onResult, onAddAnnotation = { pending = it },
            onNoteTap = { id ->
                if (canEdit) notes.find { it.id == id }?.let { pending = MarkdownSelection(it.start, it.end, it.quote, id) }
            },
            onExpand = { body ->
                val html = body["kind"].string() == "html"
                val block = body["blockIndex"].int()
                val name = body["title"].string() ?: editor.context.getString(R.string.attachment_preview)
                val htmlTarget = if (message && html && block != null) AttachmentAnnotationTarget.InlineHtml(block) else null
                body["text"].string()?.let {
                    browser.open(Document(name, htmlTarget, source = it, html = html, selection = body["selection"] as? JsonObject,
                        elementTool = body["initialTool"].string() == "element"))
                }
            },
            documentThumbnail = { href ->
                val id = parent?.asset?.assetId
                val link = options.classifyInlineLink(href) as? LinkAction.LocalFile
                if (mac.caps.attachmentImages && link != null && id != null) {
                    val file = resolvedDocImages[link.refKey]
                        ?: editor.backend.fetchAttachmentLink(mac.macId, id, link.refKey, image = true)
                            ?.also { resolvedDocImages[link.refKey] = it }
                    file?.thumb
                } else null
            },
            loadInlineImage = { images.load(it, editor) },
        ), findController = find.controller)
    pending?.let { anchor ->
        if (message) PassageEditor(editor, anchor) { pending = null }
        else if (target != null) TextEntryDialog(editor, target,
            TextAttachmentEntry(anchor.quote, "", TextAnnotationViewMode.RENDERED, start = anchor.start, end = anchor.end),
            anchor.overlapId?.minus(1)) { pending = null }
    }
}

@Composable
internal fun AssetList(files: List<AssetRef>, browser: AttachmentBrowser, readOnly: Boolean = false,
    annotations: List<SessionAttachmentAnnotation> = emptyList()) {
    val (images, otherFiles) = files.partition { it.isRasterImage }
    val imageDocs = images.map { file ->
        file.document(readOnly, annotations.find { it.pictureId == file.assetId }?.marks.orEmpty())
    }
    if (imageDocs.isNotEmpty()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            imageDocs.chunked(3).forEach { row ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { doc ->
                        val count = (doc.target?.let { browser.editor.group(it)?.count } ?: 0) + doc.marks.size
                        AssetThumbnail(requireNotNull(doc.asset), count, Modifier.weight(1f).aspectRatio(1f)) {
                            browser.open(doc, imageDocs)
                        }
                    }
                    repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                }
            }
        }
    }
    otherFiles.forEach { file ->
        val doc = file.document(readOnly)
        val n = doc.target?.let { browser.editor.group(it)?.count } ?: 0
        val subtitle = when {
            file.gone -> stringResource(R.string.attachment_unavailable)
            file.tooLarge -> stringResource(R.string.attachment_too_large)
            n > 0 -> stringResource(R.string.request_annotations_count, n)
            else -> null
        }
        RequestAttachmentTile(doc, file.size.toLong(), subtitle, enabled = !file.gone && !file.tooLarge) {
            browser.open(doc)
        }
    }
}

@Composable
internal fun rememberThumbnail(thumb: String?): ByteArray? = remember(thumb) {
    thumb?.let {
        try {
            decodeBase64Url(it.trimEnd('=').replace('+', '-').replace('/', '_'))
        } catch (_: IllegalArgumentException) {
            null
        }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun ThumbnailImage(name: String, bytes: ByteArray?) {
    val (part, hits, active) = nativeMatches(name)
    LaunchedEffect(active, hits) {
        if (active in hits.indices) part.bring.bringIntoView()
    }
    Box(Modifier.fillMaxSize().bringIntoViewRequester(part.bring), contentAlignment = Alignment.Center) {
        if (bytes != null) {
            AsyncImage(bytes, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        } else {
            Icon(Icons.Rounded.Image, null, tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.55f))
        }
        if (hits.isNotEmpty()) {
            Text(highlightMatches(AnnotatedString(name), hits, active),
                Modifier.background(Color.Black.copy(alpha = 0.65f)).padding(4.dp),
                style = MaterialTheme.typography.labelSmall, color = Color.White, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
internal fun AnnotationBadge(count: Int, modifier: Modifier) {
    if (count > 0) {
        Text(count.toString(), modifier.padding(5.dp).background(Color(0xFF7142B7), CircleShape)
            .padding(horizontal = 7.dp, vertical = 2.dp), color = Color.White,
            style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
    }
}

@Composable
private fun AssetThumbnail(file: AssetRef, count: Int, modifier: Modifier, onClick: () -> Unit) {
    Surface(onClick = onClick, shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = modifier.testTag("asset_thumb_${file.assetId}").semantics { contentDescription = file.name }) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            ThumbnailImage(file.name, rememberThumbnail(file.thumb))
            AnnotationBadge(count, Modifier.align(Alignment.TopEnd))
            if (file.gone || file.tooLarge) {
                Icon(Icons.Rounded.Warning, stringResource(if (file.gone) R.string.attachment_unavailable else R.string.attachment_too_large),
                    Modifier.align(Alignment.BottomStart).padding(5.dp).background(Color.Black.copy(alpha = 0.6f), CircleShape)
                        .padding(4.dp).size(15.dp), tint = Color(0xFFFFCC80))
            }
        }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun RequestAttachmentTile(
    doc: Document, bytes: Long?, subtitle: String?, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val ext = doc.name.substringAfterLast('.', "").lowercase()
    val (icon, accent) = when {
        doc.isImage -> Icons.Rounded.Image to colors.tertiary
        doc.mime == "application/pdf" || ext == "pdf" -> Icons.Rounded.PictureAsPdf to colors.error
        doc.mime == "text/markdown" || ext in listOf("md", "markdown", "mdown") -> Icons.AutoMirrored.Rounded.Article to colors.primary
        doc.mime.startsWith("text/x-") || ext in listOf("html", "htm", "css", "xml", "json", "js", "ts", "kt",
            "swift", "java", "py", "rs", "go", "sh", "diff", "patch") -> {
            val green = AskHumanColors.successForeground(isSystemInDarkTheme())
            Icons.Rounded.Code to green
        }
        else -> Icons.AutoMirrored.Rounded.InsertDriveFile to colors.secondary
    }
    val size = bytes?.let { Formatter.formatShortFileSize(LocalContext.current, it) }
    val (part, hits, active) = nativeMatches(doc.name)
    if (enabled && hits.isEmpty()) {
        TonalAttachmentTile(icon, doc.name, subtitle, trailing = size, onClick = onClick, modifier = modifier, accent = accent)
        return
    }
    // The standard tile always opens on tap and truncates its title. Show the full name for search matches.
    LaunchedEffect(active, hits) {
        if (active in hits.indices) part.bring.bringIntoView()
    }
    Surface(onClick = onClick, enabled = enabled, modifier = modifier.fillMaxWidth().bringIntoViewRequester(part.bring),
        shape = RoundedCornerShape(16.dp), color = colors.surfaceContainerLow,
        contentColor = if (enabled) colors.onSurface else colors.onSurfaceVariant) {
        Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, tint = if (enabled) accent else colors.onSurfaceVariant)
            Column(Modifier.weight(1f)) {
                Text(highlightMatches(AnnotatedString(doc.name), hits, active), style = MaterialTheme.typography.bodyMedium)
                if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.labelSmall)
            }
            if (size != null) Surface(shape = CircleShape, color = colors.surfaceContainerHigh) {
                Text(size, Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            }
        }
    }
}
