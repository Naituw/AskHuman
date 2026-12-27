package com.naituw.humaninloop.android.ui.request

import android.app.Activity
import android.content.Intent
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.MediaAsset
import com.naituw.humaninloop.android.platform.MediaHelper
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.android.webview.HtmlAnnotatorView
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.markdown.FindMatcher
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private data class Preview(val media: MediaAsset, val text: String? = null, val kind: PreviewLimits.Kind? = null,
    val tier: PreviewLimits.Tier = PreviewLimits.Tier.EXTERNAL, val code: Boolean = false)

private suspend fun readDocument(doc: Document, browser: AttachmentBrowser, preview: Boolean): Preview {
    val editor = browser.editor
    val bytes = when {
        doc.asset != null -> editor.backend.fetchAsset(editor.key.macId, doc.asset.assetId, variant = if (preview) "preview" else null)
        doc.reply != null -> editor.localBytes(doc.reply)
        else -> doc.source.orEmpty().encodeToByteArray()
    }
    return withContext(Dispatchers.Default) {
        val asset = if (preview) MediaAsset("${doc.name.substringBeforeLast('.')}-preview.jpg", "image/jpeg", bytes)
            else MediaAsset(doc.name, doc.mime, bytes)
        val ext = doc.name.substringAfterLast('.', "").lowercase()
        val kind = when {
            doc.html || doc.mime == "text/html" || ext in listOf("html", "htm") -> PreviewLimits.Kind.HTML
            doc.mime == "text/markdown" || ext in listOf("md", "markdown", "mdown") -> PreviewLimits.Kind.MARKDOWN
            ext in listOf("diff", "patch") || doc.mime == "text/x-diff" -> PreviewLimits.Kind.DIFF
            else -> PreviewLimits.Kind.TEXT
        }
        if (doc.isImage && doc.mime != "image/svg+xml") return@withContext Preview(asset)
        val measure = PreviewLimits.measure(kind, bytes)
        val tier = PreviewLimits.decide(kind, measure)
        if (tier == PreviewLimits.Tier.EXTERNAL || 0.toByte() in bytes) return@withContext Preview(asset)
        val text = try { bytes.decodeToString(throwOnInvalidSequence = true) }
            catch (_: java.nio.charset.CharacterCodingException) { return@withContext Preview(asset) }
        val code = kind == PreviewLimits.Kind.TEXT && doc.source == null && ext !in listOf("txt", "log", "csv", "") &&
            measure.bytes <= PreviewLimits.RENDER_BYTES && measure.lines <= PreviewLimits.RENDER_LINES
        Preview(asset, text, kind, tier, code)
    }
}

@Composable
internal fun AttachmentToolChip(selected: Boolean, onClick: () -> Unit, label: String, enabled: Boolean = true) {
    val modifier = Modifier.semantics { this.selected = selected }
    if (enabled) {
        TonalPillChip(selected, onClick, label, modifier)
    } else {
        FilledTonalButton(onClick = onClick, enabled = false, modifier = modifier, shape = CircleShape,
            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp)) { Text(label) }
    }
}

private enum class Export { SAVE, SHARE }

@Composable
private fun ViewerSystemBars() {
    val window = (LocalView.current.parent as DialogWindowProvider).window
    val dark = isSystemInDarkTheme()
    LaunchedEffect(window, dark) {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.isNavigationBarContrastEnforced = false
        // Android 15 makes these bars transparent for edge-to-edge windows.
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            window.isStatusBarContrastEnforced = false
            window.statusBarColor = android.graphics.Color.TRANSPARENT
            window.navigationBarColor = android.graphics.Color.TRANSPARENT
        }
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
    }
}

@Composable
internal fun AttachmentViewerSheet(browser: AttachmentBrowser, mac: MacRuntimeState) {
    val doc = browser.gallery[browser.current]
    val context = LocalContext.current
    val media = remember { MediaHelper(context) }
    var saving by remember { mutableStateOf<MediaAsset?>(null) }
    val saver = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val asset = saving
        saving = null
        val uri = result.data?.data
        if (result.resultCode == Activity.RESULT_OK && asset != null && uri != null) {
            browser.editor.controller.scope.launchUi(context) { media.save(asset, uri) }
        }
    }
    val search = remember(doc, browser.depth) { PageSearch() }
    fun back() {
        if (search.visible) search.close() else browser.back()
    }
    Dialog(onDismissRequest = ::back, properties = DialogProperties(
        usePlatformDefaultWidth = false, decorFitsSystemWindows = false,
    )) {
        ViewerSystemBars()
        BackHandler(onBack = ::back)
        Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).systemBarsPadding()) {
            key(doc, browser.depth) {
                val variants = doc.asset?.preview == true && mac.caps.assetPreview && doc.isImage
                var preview by remember { mutableStateOf(variants) }
                var retry by remember { mutableIntStateOf(0) }
                var content by remember(preview, retry) { mutableStateOf<Preview?>(null) }
                var error by remember(preview, retry) { mutableStateOf<String?>(null) }
                LaunchedEffect(preview, retry) {
                    try {
                        content = readDocument(doc, browser, preview)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (e: Exception) {
                        error = e.message ?: context.getString(R.string.error_action_failed)
                    }
                }
                val exportScope = rememberCoroutineScope()
                var exporting by remember { mutableStateOf(false) }
                var failedExport by remember(preview) { mutableStateOf<Export?>(null) }
                fun export(action: Export, displayed: MediaAsset) {
                    failedExport = null
                    exporting = true
                    exportScope.launch {
                        try {
                            val original = if (preview) readDocument(doc, browser, preview = false).media else displayed
                            when (action) {
                                Export.SAVE -> {
                                    saving = original
                                    saver.launch(media.createDocumentIntent(original))
                                }
                                Export.SHARE -> context.startActivity(
                                    Intent.createChooser(media.shareIntent(original), context.getString(R.string.action_share)))
                            }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (_: Exception) {
                            failedExport = action
                        } finally {
                            exporting = false
                        }
                    }
                }
                val data = content
                val editor = browser.editor.takeIf { browser.canAnnotate && doc.target != null }
                CompositionLocalProvider(LocalPageSearch provides search, LocalContentColor provides MaterialTheme.colorScheme.onBackground) {
                    Column(Modifier.fillMaxSize().imePadding().padding(horizontal = 10.dp, vertical = 6.dp)) {
                        Row(Modifier.background(MaterialTheme.colorScheme.surfaceContainerLow, MaterialTheme.shapes.large)
                            .padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                            IconButton(onClick = ::back) {
                                if (browser.depth > 0 && !search.visible) {
                                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back))
                                } else Icon(Icons.Rounded.Close, stringResource(R.string.action_close))
                            }
                            Text(doc.name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (data?.text != null) IconButton(onClick = { search.visible = true }) {
                                Icon(Icons.Rounded.Search, stringResource(R.string.action_find))
                            }
                            if (data != null) {
                                IconButton({ export(Export.SAVE, data.media) }, enabled = !exporting) {
                                    Icon(Icons.Rounded.Download, stringResource(R.string.action_save))
                                }
                                IconButton({ export(Export.SHARE, data.media) }, enabled = !exporting) {
                                    Icon(Icons.Rounded.Share, stringResource(R.string.action_share))
                                }
                            }
                        }
                        PageFindBar(search)
                        if (exporting && preview) {
                            Text(stringResource(R.string.attachment_download_original), Modifier.padding(vertical = 8.dp))
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                        failedExport?.let { action ->
                            if (data != null) Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(stringResource(R.string.error_action_failed), Modifier.weight(1f),
                                    color = MaterialTheme.colorScheme.error)
                                TextButton({ export(action, data.media) }) { Text(stringResource(R.string.action_retry)) }
                            }
                        }
                        if (variants || browser.gallery.size > 1) {
                            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                if (browser.gallery.size > 1) {
                                    IconButton({ browser.current-- }, enabled = browser.current > 0) {
                                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.attachment_previous))
                                    }
                                    Text("${browser.current + 1} / ${browser.gallery.size}")
                                    IconButton({ browser.current++ }, enabled = browser.current < browser.gallery.lastIndex) {
                                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.attachment_next))
                                    }
                                }
                                if (variants) {
                                    AttachmentToolChip(preview, { preview = true }, stringResource(R.string.attachment_preview), !exporting)
                                    AttachmentToolChip(!preview, { preview = false }, stringResource(R.string.attachment_original), !exporting)
                                }
                            }
                        }
                        val body = Modifier.weight(1f).fillMaxWidth()
                        when {
                            error != null -> {
                                Text(error.orEmpty(), Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error)
                                FilledTonalButton(onClick = { retry++ }) { Text(stringResource(R.string.action_retry)) }
                            }
                            data == null -> {
                                Text(stringResource(R.string.attachment_loading), Modifier.padding(vertical = 8.dp))
                                LinearProgressIndicator(Modifier.fillMaxWidth())
                            }
                            doc.isImage && doc.mime != "image/svg+xml" -> ImageAnnotations(doc, data.media.bytes,
                                editor?.takeIf { mac.caps.attachmentAnnotations }, body)
                            data.text == null -> TonalCard(Modifier.padding(top = 12.dp)) {
                                Text(stringResource(R.string.attachment_no_preview),
                                    Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge)
                            }
                            else -> TextPreview(doc, data, browser, mac, editor, search, body)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TextPreview(
    doc: Document, data: Preview, browser: AttachmentBrowser, mac: MacRuntimeState,
    editor: RequestEditor?, search: PageSearch, modifier: Modifier,
) {
    val text = requireNotNull(data.text)
    val target = doc.target
    val group = target?.let { editor?.group(it) } as? AttachmentAnnotationGroup.Text
    val entry = doc.jumpIndex?.let { group?.entries?.getOrNull(it) }
    val html = data.kind == PreviewLimits.Kind.HTML
    val svg = doc.mime == "image/svg+xml"
    val rich = data.tier == PreviewLimits.Tier.RICH || data.code || svg
    var rendered by remember { mutableStateOf(rich && doc.lines == null && entry?.viewMode != TextAnnotationViewMode.RAW) }
    var wrap by remember { mutableStateOf(true) }
    val markup = remember(text, data.kind, data.code) {
        if (svg) {
            val encoded = android.util.Base64.encodeToString(data.media.bytes, android.util.Base64.NO_WRAP)
            """<meta name="viewport" content="width=device-width"><img style="width:100%;height:94vh;object-fit:contain"
                src="data:image/svg+xml;base64,$encoded">"""
        } else if (data.code || data.kind == PreviewLimits.Kind.DIFF) {
            val ticks = Regex("`+").findAll(text).maxOfOrNull { it.value.length } ?: 0
            val fence = "`".repeat(maxOf(3, ticks + 1))
            val lang = if (data.code) doc.name.substringAfterLast('.').filter(Char::isLetterOrDigit) else "diff"
            "$fence$lang\n$text\n$fence"
        } else text
    }
    LaunchedEffect(entry) {
        if (entry != null) { search.visible = true; search.search(entry.quote, true) }
    }
    Column(modifier) {
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (rich) {
                AttachmentToolChip(rendered, { rendered = true }, stringResource(R.string.attachment_rendered))
                AttachmentToolChip(!rendered, { rendered = false }, stringResource(R.string.attachment_source))
            }
            if (!rendered) AttachmentToolChip(wrap, { wrap = !wrap }, stringResource(R.string.attachment_wrap_lines))
        }
        val body = Modifier.fillMaxWidth().weight(1f)
        when {
            !rendered -> SourcePreview(text, doc.lines, editor?.takeIf { mac.caps.attachmentAnnotations && !html },
                target, search, body, wrap)
            svg -> HtmlAnnotatorView(markup, body)
            html -> HtmlAnnotations(doc, text, editor?.takeIf { mac.caps.htmlAnnotations }, body)
            else -> TonalCard(body) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) {
                    RequestMarkdown(markup, browser, mac, parent = doc, readOnly = editor == null)
                }
            }
        }
    }
}

@Composable
private fun SourcePreview(
    text: String, lines: LongRange?, editor: RequestEditor?, target: AttachmentAnnotationTarget?,
    search: PageSearch, modifier: Modifier, wrap: Boolean,
) {
    val part = rememberFindSection(search)
    val hits by produceState(emptyList<IntRange>(), text, search.query, search.matchCase) {
        val query = search.query
        val matchCase = search.matchCase
        value = withContext(Dispatchers.Default) { FindMatcher.ranges(query, text, matchCase, collapsesWhitespace = false) }
    }
    SideEffect { part.count = hits.size }
    val active = search.active(part)
    val offsets = remember(text) {
        buildList { add(0); text.forEachIndexed { i, c -> if (c == '\n') add(i + 1) } }
    }
    fun lineOf(offset: Int) = offsets.binarySearch(offset).let { if (it >= 0) it else -it - 2 }
    val line = hits.getOrNull(active)?.let { lineOf(it.first) } ?: lines?.first?.takeIf { it <= offsets.size }?.toInt()?.minus(1)
    val style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurface)
    val horizontal = rememberScrollState()
    val width = if (wrap) Modifier.fillMaxWidth() else Modifier.horizontalScroll(horizontal)
    val shade = MaterialTheme.colorScheme.primaryContainer
    if (text.length > 100_000 || offsets.size > 1500) {
        val scroll = rememberLazyListState()
        LaunchedEffect(line) { if (line != null) scroll.scrollToItem(line) }
        SelectionContainer(modifier) {
            LazyColumn(Modifier.fillMaxSize().then(width), state = scroll) {
                items(offsets.size) { i ->
                    val start = offsets[i]
                    val end = offsets.getOrNull(i + 1)?.minus(1) ?: text.length
                    val value = text.substring(start, end)
                    val first = hits.binarySearch { it.last.compareTo(start) }.let { if (it < 0) -it - 1 else it }
                    val ranges = hits.subList(first, hits.size).asSequence().takeWhile { it.first < end }
                        .map { maxOf(0, it.first - start)..minOf(value.lastIndex, it.last - start) }.toList()
                    val highlight = lines != null && (i + 1L) in lines
                    Text(highlightMatches(AnnotatedString(value), ranges, active - first),
                        if (highlight) Modifier.background(shade) else Modifier, style = style, softWrap = wrap)
                }
            }
        }
        return
    }
    var selection by remember(text) { mutableStateOf(TextRange.Zero) }
    val display = remember(hits, active, text, lines, shade) {
        val value = buildAnnotatedString {
            append(text)
            if (lines != null && lines.first <= offsets.size) {
                addStyle(SpanStyle(background = shade), offsets[lines.first.toInt() - 1],
                    offsets.getOrNull(lines.last.coerceAtMost(offsets.size.toLong()).toInt()) ?: text.length)
            }
        }
        highlightMatches(value, hits, active)
    }
    val scroll = rememberScrollState()
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    LaunchedEffect(layout, line, active) {
        val pos = hits.getOrNull(active)?.first ?: line?.let { offsets[it] } ?: return@LaunchedEffect
        val rect = layout?.getCursorRect(pos) ?: return@LaunchedEffect
        scroll.scrollTo(rect.top.toInt())
        if (!wrap) horizontal.scrollTo(rect.left.toInt())
    }
    var pending by remember { mutableStateOf<TextAttachmentEntry?>(null) }
    Column(modifier) {
        if (editor != null && target != null && !selection.collapsed) {
            val quote = text.substring(selection.min, selection.max)
            FilledTonalButton(onClick = {
                pending = TextAttachmentEntry(quote, "", TextAnnotationViewMode.RAW,
                    lineStart = lineOf(selection.min) + 1, lineEnd = lineOf(selection.max - 1) + 1,
                    start = selection.min, end = selection.max)
            }, enabled = quote.isNotBlank() && quote.codePointCount(0, quote.length) <= MAX_QUOTE_CHARS &&
                (editor.group(target)?.count ?: 0) < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET &&
                editor.draft.annotationCount < MAX_TOTAL_ANNOTATIONS) { Text(stringResource(R.string.action_add_annotation)) }
        }
        Box(Modifier.weight(1f).verticalScroll(scroll).then(width)) {
            BasicTextField(TextFieldValue(display, selection), { selection = it.selection },
                readOnly = true, textStyle = style, onTextLayout = { layout = it })
        }
    }
    if (editor != null && target != null) pending?.let { entry ->
        TextEntryDialog(editor, target, entry, null) { pending = null; selection = TextRange.Zero }
    }
}

@Composable
internal fun TextEntryDialog(
    editor: RequestEditor, target: AttachmentAnnotationTarget, entry: TextAttachmentEntry, index: Int?, dismiss: () -> Unit,
) {
    val entries = (editor.group(target) as? AttachmentAnnotationGroup.Text)?.entries.orEmpty()
    val existing = index?.let { entries.getOrNull(it) }
    fun commit(items: List<TextAttachmentEntry>) {
        editor.update(AttachmentAnnotationGroup.Text(target, items))
        dismiss()
    }
    NoteDialog(target.label, entry.quote, existing?.note.orEmpty(), true, dismiss,
        delete = existing?.let { { commit(entries - it) } }) { note ->
        commit(if (existing == null) entries + entry.copy(note = note)
            else entries.mapIndexed { i, e -> if (i == index) e.copy(note = note) else e })
    }
}
