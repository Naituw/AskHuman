package com.naituw.humaninloop.android.ui.request

import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.pdf.PdfRenderer
import android.os.Build
import android.os.ParcelFileDescriptor
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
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
import coil.compose.AsyncImage
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.MediaAsset
import com.naituw.humaninloop.android.platform.MediaHelper
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.webview.HtmlAnnotatorView
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.markdown.FindMatcher
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.math.abs
import kotlin.math.roundToInt

private val Document.isPdf get() = !isImage && (mime == "application/pdf" || name.endsWith(".pdf", ignoreCase = true))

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
        if (doc.isRasterImage || doc.isPdf) return@withContext Preview(asset)
        val ext = doc.name.substringAfterLast('.', "").lowercase()
        val kind = when {
            doc.html || doc.mime == "text/html" || ext in listOf("html", "htm") -> PreviewLimits.Kind.HTML
            doc.mime == "text/markdown" || ext in listOf("md", "markdown", "mdown") -> PreviewLimits.Kind.MARKDOWN
            ext in listOf("diff", "patch") || doc.mime == "text/x-diff" -> PreviewLimits.Kind.DIFF
            else -> PreviewLimits.Kind.TEXT
        }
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
private typealias ExportFile = suspend (Export, MediaAsset, ViewerAction) -> Unit

@Composable
private fun ViewerSystemBars(forceDark: Boolean) {
    val window = (LocalView.current.parent as? DialogWindowProvider)?.window ?: return
    val dark = forceDark || isSystemInDarkTheme()
    DisposableEffect(window, dark, forceDark) {
        val dim = window.attributes.dimAmount
        if (forceDark) window.setDimAmount(0f)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.isNavigationBarContrastEnforced = false
        // Android 15 makes these bars transparent for edge-to-edge windows.
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            window.isStatusBarContrastEnforced = false
            window.statusBarColor = android.graphics.Color.TRANSPARENT
            window.navigationBarColor = android.graphics.Color.TRANSPARENT
        }
        fun applyBars() {
            WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = !dark
                isAppearanceLightNavigationBars = !dark
            }
        }
        applyBars()
        // Re-apply after DialogWrapper finishes attaching its window flags on Android 15.
        window.decorView.post(::applyBars)
        onDispose { if (forceDark) window.setDimAmount(dim) }
    }
}

@Composable
internal fun AttachmentViewerSheet(browser: AttachmentBrowser, mac: MacRuntimeState) {
    val gallery = browser.gallery
    val doc = gallery[browser.current.coerceIn(0, gallery.lastIndex)]
    val context = LocalContext.current
    val media = remember { MediaHelper(context) }
    var saving by remember { mutableStateOf<Pair<MediaAsset, ViewerAction>?>(null) }
    val saver = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val pending = saving
        saving = null
        val uri = result.data?.data
        if (result.resultCode == Activity.RESULT_OK && pending != null && uri != null) {
            val (asset, action) = pending
            action.start(browser.editor.controller.scope) { media.save(asset, uri) }
        }
    }
    val search = remember(doc, browser.depth) { PageSearch() }
    fun back() {
        if (search.visible) search.close() else browser.back()
    }
    suspend fun export(which: Export, original: MediaAsset, action: ViewerAction) {
        when (which) {
            Export.SAVE -> {
                saving = original to action
                saver.launch(media.createDocumentIntent(original))
            }
            Export.SHARE -> context.startActivity(
                Intent.createChooser(media.shareIntent(original), context.getString(R.string.action_share)))
        }
    }
    Dialog(onDismissRequest = ::back, properties = DialogProperties(
        usePlatformDefaultWidth = false, decorFitsSystemWindows = false,
    )) {
        BackHandler(onBack = ::back)
        if (gallery.isNotEmpty() && gallery.all { it.isRasterImage }) {
            ViewerSystemBars(forceDark = true)
            key(gallery, browser.depth) {
                ImageGallery(gallery, browser, mac, ::export)
            }
        } else {
            ViewerSystemBars(forceDark = false)
            key(doc, browser.depth) {
                DocumentViewer(doc, browser, mac, search, ::back, ::export)
            }
        }
    }
}

private class ViewerAction(private val viewerScope: CoroutineScope) {
    var busy by mutableStateOf(false)
        private set
    var retry by mutableStateOf<(() -> Unit)?>(null)
        private set

    fun start(scope: CoroutineScope = viewerScope, action: suspend () -> Unit) {
        busy = true
        retry = null
        scope.launch {
            try {
                action()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                retry = { start(scope, action) }
            } finally {
                busy = false
            }
        }
    }
}

@Composable
private fun ViewerBackButton(nested: Boolean, back: () -> Unit) {
    IconButton(onClick = back) {
        if (nested) Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back))
        else Icon(Icons.Rounded.Close, stringResource(R.string.action_close))
    }
}

@Composable
private fun ExportButtons(enabled: Boolean, export: (Export) -> Unit) {
    IconButton({ export(Export.SAVE) }, enabled = enabled) {
        Icon(Icons.Rounded.Download, stringResource(R.string.action_save))
    }
    IconButton({ export(Export.SHARE) }, enabled = enabled) {
        Icon(Icons.Rounded.Share, stringResource(R.string.action_share))
    }
}

@Composable
private fun ImageGallery(gallery: List<Document>, browser: AttachmentBrowser, mac: MacRuntimeState, export: ExportFile) {
    val cache = remember(browser.gallery, browser.depth) { mutableStateMapOf<Pair<Int, Boolean>, MediaAsset>() }
    val pagerState = rememberPagerState(initialPage = browser.current.coerceIn(0, gallery.lastIndex)) { gallery.size }
    val currentIndex = pagerState.settledPage
    val doc = gallery[currentIndex]
    val editor = browser.editor.takeIf { browser.canAnnotate && mac.caps.attachmentAnnotations && doc.target != null }
    val currentMarks = doc.imageMarks(browser.editor)
    val annotations = remember(currentIndex, editor) { ImageAnnotationState(doc.jumpIndex) }
    val tool = annotations.tool
    var chromeVisible by remember { mutableStateOf(true) }
    var currentPageZoomed by remember(currentIndex) { mutableStateOf(false) }
    var dismissOffsetY by remember(currentIndex) { mutableFloatStateOf(0f) }
    val fadeDistance = with(LocalDensity.current) { 300.dp.toPx() }
    LaunchedEffect(currentIndex, pagerState.isScrollInProgress) {
        browser.current = currentIndex
        if (!pagerState.isScrollInProgress) {
            cache.keys.removeAll { (page, _) -> abs(page - currentIndex) > 1 }
        }
    }
    LaunchedEffect(browser.current) {
        val page = browser.current.coerceIn(0, gallery.lastIndex)
        if (page != pagerState.settledPage) pagerState.scrollToPage(page)
    }

    fun hasPreview(item: Document) = item.asset?.preview == true && mac.caps.assetPreview
    fun displayed(index: Int) = cache[index to true] ?: cache[index to false]

    CompositionLocalProvider(LocalContentColor provides Color.White) {
        Box(Modifier.fillMaxSize()) {
            Box(Modifier.matchParentSize().graphicsLayer {
                alpha = 1f - 0.65f * (dismissOffsetY / fadeDistance).coerceIn(0f, 1f)
            }.background(Color.Black))
            HorizontalPager(
                state = pagerState, beyondViewportPageCount = 1,
                userScrollEnabled = tool == ImageTool.Zoom && !currentPageZoomed,
                modifier = Modifier.fillMaxSize().testTag("image_gallery_pager"),
            ) { index ->
                val item = gallery[index]
                val data = displayed(index)
                if (data == null) {
                    val preview = hasPreview(item)
                    GalleryLoading(item, browser, preview, onToggleChrome = { chromeVisible = !chromeVisible }) {
                        cache[index to !preview] = it
                    }
                } else {
                    val active = index == currentIndex
                    ImageAnnotations(
                        item, data.bytes, if (active) currentMarks else item.imageMarks(browser.editor),
                        annotations.takeIf { active }, onToggleChrome = { chromeVisible = !chromeVisible },
                        onSelect = { mark ->
                            chromeVisible = true
                            annotations.select(mark, editor != null)
                        },
                        onZoomChanged = { zoomed, atEdge ->
                            // Keep the pager listening at a horizontal limit for the next outward drag.
                            currentPageZoomed = zoomed && !atEdge
                        },
                        onDismissOffset = { dismissOffsetY = it }, onDismiss = browser::back,
                        imageModifier = Modifier.graphicsLayer {
                            if (active) {
                                translationY = dismissOffsetY
                                scaleX = 1f - 0.14f * (dismissOffsetY / fadeDistance).coerceIn(0f, 1f)
                                scaleY = scaleX
                            }
                        },
                    )
                }
            }
            val variants = hasPreview(doc)
            val showingPreview = cache[currentIndex to false] != null && cache[currentIndex to true] == null
            key(currentIndex) {
                val scope = rememberCoroutineScope()
                val action = remember { ViewerAction(scope) }
                fun original(exportAs: Export?) {
                    action.start {
                        val media = cache[currentIndex to true] ?: readDocument(doc, browser, preview = false).media
                            .also { cache[currentIndex to true] = it }
                        if (exportAs != null) export(exportAs, media, action)
                    }
                }
                AnimatedVisibility(chromeVisible, Modifier.align(Alignment.TopCenter), enter = fadeIn(), exit = fadeOut()) {
                    GalleryHeader(doc, currentIndex, gallery.size, browser.depth > 0, browser::back,
                        variants && showingPreview, displayed(currentIndex) != null, action, ::original)
                }
            }
            if (editor != null || currentMarks.isNotEmpty()) {
                AnimatedVisibility(chromeVisible, Modifier.align(Alignment.BottomCenter), enter = fadeIn(), exit = fadeOut()) {
                    ImageAnnotationBar(annotations, currentMarks, doc.target, editor)
                }
            }
            if (editor != null) {
                ImageMarkDialog(annotations, currentMarks, requireNotNull(doc.target), editor)
            }
        }
    }
}

@Composable
private fun GalleryLoading(
    doc: Document, browser: AttachmentBrowser, preview: Boolean, onToggleChrome: () -> Unit, loaded: (MediaAsset) -> Unit,
) {
    val context = LocalContext.current
    val file = doc.asset
    var retry by remember { mutableIntStateOf(0) }
    var error by remember(retry) { mutableStateOf<String?>(null) }
    val unavailable = file?.gone == true || file?.tooLarge == true
    LaunchedEffect(preview, retry) {
        if (unavailable) return@LaunchedEffect
        try {
            loaded(readDocument(doc, browser, preview).media)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (e: Exception) {
            error = e.message ?: context.getString(R.string.error_action_failed)
        }
    }
    Box(Modifier.fillMaxSize().clickable(interactionSource = null, indication = null, onClick = onToggleChrome),
        contentAlignment = Alignment.Center) {
        rememberThumbnail(file?.thumb)?.let {
            AsyncImage(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
        }
        if (unavailable || error != null) {
            Column(Modifier.background(Color.Black.copy(alpha = 0.75f), RoundedCornerShape(16.dp)).padding(16.dp),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Text(error ?: stringResource(if (file?.gone == true) R.string.attachment_unavailable else R.string.attachment_too_large))
                if (!unavailable) TextButton({ retry++ }) { Text(stringResource(R.string.action_retry), color = Color.White) }
            }
        } else {
            CircularProgressIndicator(Modifier.size(32.dp), color = Color.White.copy(alpha = 0.8f), strokeWidth = 2.dp)
        }
    }
}

@Composable
private fun GalleryHeader(
    doc: Document, currentIndex: Int, count: Int, nested: Boolean, back: () -> Unit,
    showingPreview: Boolean, loaded: Boolean, action: ViewerAction, original: (Export?) -> Unit,
) {
    val scrim = Color.Black.copy(alpha = 0.65f)
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.fillMaxWidth().background(scrim).statusBarsPadding()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
            .padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            ViewerBackButton(nested, back)
            Column(Modifier.weight(1f)) {
                Text(doc.name, color = Color.White, style = MaterialTheme.typography.titleMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (count > 1) {
                    val posDesc = stringResource(R.string.attachment_image_position, currentIndex + 1, count)
                    Text("${currentIndex + 1} / $count", Modifier.testTag("gallery_page_indicator")
                        .semantics { contentDescription = posDesc }, color = Color.White.copy(alpha = 0.78f),
                        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"))
                }
            }
            if (showingPreview && doc.asset != null) {
                val size = Formatter.formatShortFileSize(LocalContext.current, doc.asset.size.toLong())
                Button({ original(null) }, enabled = !action.busy, modifier = Modifier.testTag("gallery_original_button"),
                    colors = ButtonDefaults.buttonColors(containerColor = Color.White.copy(alpha = 0.17f), contentColor = Color.White),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                    Text(stringResource(R.string.attachment_original_size, size), style = MaterialTheme.typography.labelMedium, maxLines = 1)
                }
            }
            ExportButtons(loaded && !action.busy, original)
        }
        val retry = action.retry
        if ((action.busy && showingPreview) || retry != null) {
            Row(Modifier.padding(top = 8.dp).background(scrim, CircleShape).padding(horizontal = 14.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (retry == null) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Color.White)
                    Text(stringResource(R.string.attachment_download_original), style = MaterialTheme.typography.labelMedium)
                } else {
                    Text(stringResource(R.string.error_action_failed), style = MaterialTheme.typography.labelMedium)
                    TextButton(retry) { Text(stringResource(R.string.action_retry), color = Color.White) }
                }
            }
        }
    }
}

@Composable
private fun DocumentViewer(
    doc: Document, browser: AttachmentBrowser, mac: MacRuntimeState, search: PageSearch,
    back: () -> Unit, export: ExportFile,
) {
    val context = LocalContext.current
    var retry by remember { mutableIntStateOf(0) }
    var content by remember(retry) { mutableStateOf<Preview?>(null) }
    var error by remember(retry) { mutableStateOf<String?>(null) }
    LaunchedEffect(retry) {
        try {
            content = readDocument(doc, browser, preview = false)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (e: Exception) {
            error = e.message ?: context.getString(R.string.error_action_failed)
        }
    }
    val scope = rememberCoroutineScope()
    val action = remember { ViewerAction(scope) }
    val data = content
    val editor = browser.editor.takeIf { browser.canAnnotate && doc.target != null }
    CompositionLocalProvider(LocalPageSearch provides search, LocalContentColor provides MaterialTheme.colorScheme.onBackground) {
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).systemBarsPadding()
            .imePadding().padding(horizontal = 10.dp, vertical = 6.dp)) {
            Row(Modifier.background(MaterialTheme.colorScheme.surfaceContainerLow, MaterialTheme.shapes.large)
                .padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                ViewerBackButton(browser.depth > 0 && !search.visible, back)
                Text(doc.name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (data?.text != null) IconButton(onClick = { search.visible = true }) {
                    Icon(Icons.Rounded.Search, stringResource(R.string.action_find))
                }
                if (data != null) ExportButtons(!action.busy) { which -> action.start { export(which, data.media, action) } }
            }
            PageFindBar(search)
            action.retry?.let { again ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.error_action_failed), Modifier.weight(1f), color = MaterialTheme.colorScheme.error)
                    TextButton(again) { Text(stringResource(R.string.action_retry)) }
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
                doc.isPdf -> PdfPreview(data.media.bytes, body)
                data.text == null -> NoPreview()
                else -> TextPreview(doc, data, browser, mac, editor, search, body)
            }
        }
    }
}

@Composable
private fun NoPreview() {
    TonalCard(Modifier.padding(top = 12.dp)) {
        Text(stringResource(R.string.attachment_no_preview), Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge)
    }
}

private class PdfPages(val scope: CoroutineScope, private val renderer: PdfRenderer) {
    val count = renderer.pageCount
    private val lock = Mutex()

    // PdfRenderer allows only one open page at a time.
    suspend fun render(index: Int, width: Int): ImageBitmap = lock.withLock {
        renderer.openPage(index).use { page ->
            val scale = minOf(width.toFloat() / page.width, 4096f / page.height)
            val bitmap = Bitmap.createBitmap((page.width * scale).roundToInt().coerceAtLeast(1),
                (page.height * scale).roundToInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(android.graphics.Color.WHITE)
            page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
            bitmap.asImageBitmap()
        }
    }
}

@Composable
private fun PdfPreview(bytes: ByteArray, modifier: Modifier) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var pages by remember(bytes) { mutableStateOf<PdfPages?>(null) }
    var failed by remember(bytes) { mutableStateOf(false) }
    DisposableEffect(bytes) {
        val owner = scope.launch(Dispatchers.IO) {
            try {
                val file = File.createTempFile("preview-", ".pdf", context.cacheDir)
                try {
                    file.writeBytes(bytes)
                    ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).use { fd ->
                        PdfRenderer(fd).use { renderer ->
                            check(renderer.pageCount > 0)
                            // Closing the viewer cancels and joins page renders before closing the renderer.
                            coroutineScope {
                                pages = PdfPages(this, renderer)
                                awaitCancellation()
                            }
                        }
                    }
                } finally {
                    file.delete()
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                failed = true
            }
        }
        onDispose { owner.cancel() }
    }
    val pdf = pages
    when {
        failed -> NoPreview()
        pdf == null -> Box(modifier, contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        else -> BoxWithConstraints(modifier) {
            val width = constraints.maxWidth.coerceAtMost(1600)
            LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(vertical = 12.dp)) {
                items(pdf.count) { index ->
                    var image by remember(pdf, index, width) { mutableStateOf<ImageBitmap?>(null) }
                    DisposableEffect(pdf, index, width) {
                        val render = pdf.scope.launch { image = pdf.render(index, width) }
                        onDispose { render.cancel() }
                    }
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        val bitmap = image
                        if (bitmap == null) {
                            Box(Modifier.fillMaxWidth().aspectRatio(0.71f).background(Color.White),
                                contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp)) }
                        } else {
                            Image(
                                bitmap, null,
                                Modifier.fillMaxWidth().testTag("pdf_page_image_$index"),
                                contentScale = ContentScale.FillWidth,
                            )
                        }
                        Text(stringResource(R.string.attachment_pdf_page, index + 1, pdf.count),
                            Modifier.padding(top = 4.dp), style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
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
