package com.naituw.humaninloop.android.ui.request

import android.content.Intent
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.compose.AsyncImage
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.TonalAttachmentTile
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.webview.*
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.messageAreaText
import com.naituw.humaninloop.markdown.*
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.DraftAttachment
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.serialization.json.JsonObject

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
) {
    val isImage get() = asset?.isImage ?: reply?.isImage ?: false
    val mime get() = asset?.mime ?: reply?.mime ?: if (html) "text/html" else "text/plain"
    val isRasterImage get() = isImage && mime != "image/svg+xml"
}

private fun AssetRef.document(readOnly: Boolean, marks: List<ImageMark> = emptyList()): Document {
    val target = if (readOnly) null else AttachmentAnnotationTarget.Attachment(assetId = assetId, name = name)
    return Document(name, target, asset = this, marks = marks)
}

internal class AttachmentBrowser(
    val editor: RequestEditor,
    val request: RequestView,
    val scope: CoroutineScope,
    val onOpenTodo: (String) -> Unit,
    private val editable: () -> Boolean,
) {
    private val parents = mutableStateListOf<Pair<List<Document>, Int>>()
    val depth get() = parents.size
    var gallery by mutableStateOf(emptyList<Document>())
        private set
    var current by mutableIntStateOf(0)
    var external by mutableStateOf<String?>(null)
    val canAnnotate get() = editable()
    private val known = mutableMapOf<AttachmentAnnotationTarget, Document>()
    private val macId get() = editor.key.macId

    fun open(document: Document, all: List<Document> = listOf(document)) {
        if (gallery.isNotEmpty()) parents.add(gallery to current)
        document.target?.let { known[it] = document }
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

    fun link(action: LinkAction, refs: List<InlineAssetRef>, parent: Document?, readOnly: Boolean) {
        when (action) {
            is LinkAction.TodoRef -> {
                parents.clear()
                gallery = emptyList()
                onOpenTodo(action.id)
            }
            is LinkAction.ExternalWeb -> external = action.url
            is LinkAction.Localhost -> notice(R.string.attachment_localhost)
            is LinkAction.Rejected -> notice(R.string.attachment_invalid_link)
            is LinkAction.LocalFile -> scope.launchUi(editor.context) {
                val ref = refs.find { action.refKey in it.refKeys }
                val parentId = parent?.asset?.assetId
                val file = when {
                    parentId != null -> editor.backend.fetchAttachmentLink(macId, parentId, action.refKey)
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
                    val doc = file.document(readOnly)
                    if (doc.isRasterImage) {
                        val requestFiles = if (readOnly) emptyList() else request.ask?.message?.files.orEmpty()
                        val available = (refs.mapNotNull { it.asset } + requestFiles)
                            .filter { it.isImage && it.mime != "image/svg+xml" && !it.gone && !it.tooLarge }
                        val allImageDocs = (available + file)
                            .distinctBy { it.assetId }
                            .map { if (it.assetId == file.assetId) doc else it.document(readOnly) }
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

// A document can only ask its owning Mac to resolve links actually present in that document.
private fun documentRefs(source: String): List<InlineAssetRef> {
    val keys = mutableSetOf<String>()
    fun add(href: String) { InlineRefKey.normalize(href)?.let { keys.add(it.refKey) } }
    fun inline(nodes: Inlines) {
        nodes.forEach { node ->
            when (node) {
                is MarkdownInline.Link -> add(node.href)
                is MarkdownInline.Image -> add(node.source)
                is MarkdownInline.Strong -> inline(node.content)
                is MarkdownInline.Emphasis -> inline(node.content)
                is MarkdownInline.Strike -> inline(node.content)
                else -> Unit
            }
        }
    }
    fun visit(blocks: List<MarkdownBlock>) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> inline(block.content)
                is MarkdownBlock.Paragraph -> inline(block.content)
                is MarkdownBlock.ListBlock -> block.items.forEach { visit(it.blocks) }
                is MarkdownBlock.Quote -> visit(block.blocks)
                is MarkdownBlock.Table -> (block.header + block.rows.flatten()).forEach(::inline)
                is MarkdownBlock.Image -> add(block.source)
                else -> Unit
            }
        }
    }
    visit(NativeMarkdown.parse(source))
    return keys.map { InlineAssetRef(listOf(it), InlineAssetStatus.FILE) }
}

private class InlineImages(private val refs: List<InlineAssetRef>) : InlineAssetProvider {
    private val data = object : LruCache<String, Pair<String, ByteArray>>(2 * MAX_ASSET_BYTES) {
        override fun sizeOf(key: String, value: Pair<String, ByteArray>) = value.second.size
    }
    override fun open(assetId: String) = data[assetId]?.let { InlineImage(it.first, it.second.inputStream()) }

    suspend fun load(id: String, editor: RequestEditor): Boolean {
        val file = refs.firstNotNullOfOrNull { it.asset?.takeIf { asset -> asset.assetId == id } } ?: return false
        return try {
            val bytes = editor.backend.fetchAsset(editor.key.macId, id, if (file.preview) "preview" else null)
            data.put(id, (if (file.preview) "image/jpeg" else file.mime) to bytes)
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            false
        }
    }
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
    val assets = remember(inlineAssets, source, links) {
        if (links && parent?.asset?.projectFileLinks == true) documentRefs(source) else inlineAssets
    }
    val images = remember(assets) { InlineImages(assets) }
    val options = remember(assets, refs, links, parent) {
        WebMarkdownOptions(inlineRefs = assets, assetProvider = images, inlineAutoUpgrade = true,
            attachmentLinks = links, projectFileLinks = !attachment || parent?.asset?.projectFileLinks == true,
            todoRefs = refs.filter { it.kind == "todo" }.associate { it.id to it.state })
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
            onLink = { browser.link(it, assets, parent, readOnly) },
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
                    editor.backend.fetchAttachmentLink(mac.macId, id, link.refKey, image = true)?.thumb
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
    val (images, otherFiles) = files.partition { it.isImage && it.mime != "image/svg+xml" }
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
    doc: Document, bytes: Long, subtitle: String?, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit,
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
    val size = Formatter.formatShortFileSize(LocalContext.current, bytes)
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
            Surface(shape = CircleShape, color = colors.surfaceContainerHigh) {
                Text(size, Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            }
        }
    }
}
