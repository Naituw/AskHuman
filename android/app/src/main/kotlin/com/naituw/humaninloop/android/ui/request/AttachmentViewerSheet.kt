package com.naituw.humaninloop.android.ui.request

import android.app.Activity
import android.content.ActivityNotFoundException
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
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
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
import androidx.compose.ui.text.style.TextAlign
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
import com.naituw.humaninloop.android.platform.imageExtensionForMime
import com.naituw.humaninloop.android.platform.imageFormatLabel
import com.naituw.humaninloop.android.platform.sniffImageMime
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.webview.HtmlAnnotatorView
import com.naituw.humaninloop.android.webview.SourceNote
import com.naituw.humaninloop.android.webview.SourceSelection
import com.naituw.humaninloop.android.webview.SourceWebView
import com.naituw.humaninloop.android.webview.supportsWebBridge
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.markdown.FindMatcher
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.AssetKey
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException
import kotlin.math.abs
import kotlin.math.roundToInt

private val Document.isPdf get() = !isImage && (mime == "application/pdf" || name.endsWith(".pdf", ignoreCase = true))

private data class Preview(
    val media: MediaAsset,
    val text: String? = null,
    val kind: PreviewLimits.Kind? = null,
    val tier: PreviewLimits.Tier = PreviewLimits.Tier.EXTERNAL,
    val isPreview: Boolean = false,
)

private fun SessionExchange.refreshedAsset(file: AssetRef, browser: AttachmentBrowser): AssetRef? {
    val inline = inlineAssets.mapNotNull { it.asset }
    val all = pictures + inline + qs.flatMap { it.pictures }
    all.find { it.assetId == file.assetId }?.let { return it }

    // Live IDs change when the Mac stores pictures. Restrict recovery to exact slot or inline refKey identity.
    val slot = browser.request.ask?.message?.files.orEmpty().filter { it.isRasterImage }
        .indexOfFirst { it.assetId == file.assetId }
    if (slot >= 0) {
        return pictures.getOrNull(slot)
    }
    val ref = browser.request.inlineAssets.find { it.asset?.assetId == file.assetId }
    if (ref != null) {
        return inlineAssets.find { it.refKeys.any(ref.refKeys::contains) }?.asset
    }
    return null
}

private class AssetUnavailable(editor: RequestEditor) : IOException(editor.context.getString(R.string.attachment_unavailable))

private fun Exception.isMissingAsset() = this !is CancellationException &&
    (message?.contains("notFound", ignoreCase = true) == true || message?.contains("expired", ignoreCase = true) == true)

private suspend fun AttachmentBrowser.fetchBytes(file: AssetRef, mac: MacRuntimeState, preview: Boolean): Pair<ByteArray, Boolean> {
    val backend = editor.backend
    val requestId = historyRequestId
    val variant = if (preview) "preview" else null
    // The exchange may have arrived after the user opened a live thumbnail.
    val cached = if (requestId != null) backend.state.value.historyExchanges[editor.key]?.refreshedAsset(file, this) else null
    val asset = cached ?: file
    if (asset.gone) throw AssetUnavailable(editor)
    if (requestId != null) {
        // Reuse an original previously cached under its live request ID even after history ID replacement or disconnect.
        val live = historyLiveFallback(asset.assetId)
        if (live != null) {
            val localOriginal = withContext(Dispatchers.IO) {
                editor.controller.localStore.asset(AssetKey(mac.macId, live.assetId, null), live.sha256)
            }
            if (localOriginal != null) return localOriginal to false
        }
    }
    val refreshed = try {
        return backend.fetchAsset(mac.macId, asset.assetId, variant) to preview
    } catch (e: Exception) {
        if (requestId == null || !e.isMissingAsset()) throw e
        if (!mac.online || !mac.caps.sessionHistory) throw AssetUnavailable(editor)
        backend.fetchHistoryExchange(mac.macId, requestId)?.refreshedAsset(file, this)
    }
    if (refreshed == null || refreshed.gone) throw AssetUnavailable(editor)
    return try {
        backend.fetchAsset(mac.macId, refreshed.assetId, variant) to preview
    } catch (e: Exception) {
        if (e.isMissingAsset()) throw AssetUnavailable(editor)
        throw e
    }
}

private suspend fun resolveDocument(doc: Document, browser: AttachmentBrowser, mac: MacRuntimeState): Document {
    val lazy = doc.lazyDocImage
    if (doc.asset != null || lazy == null) return doc
    val resolved = browser.editor.backend.fetchAttachmentLink(mac.macId, lazy.parentAssetId, lazy.refKey, image = true)
        ?: throw AssetUnavailable(browser.editor)
    return resolved.document(
        lazy.readOnly,
        marks = if (lazy.readOnly) browser.historyMarks()[resolved.assetId].orEmpty() else emptyList(),
    ).also(browser::remember)
}

private suspend fun readDocument(doc: Document, browser: AttachmentBrowser, mac: MacRuntimeState, preview: Boolean): Preview {
    val resolvedDoc = resolveDocument(doc, browser, mac)
    val editor = browser.editor
    val effectivePreview = preview && resolvedDoc.asset?.preview == true && mac.caps.assetPreview
    val (bytes, actualPreview) = when {
        resolvedDoc.asset != null -> browser.fetchBytes(resolvedDoc.asset, mac, effectivePreview)
        resolvedDoc.reply != null -> editor.localBytes(resolvedDoc.reply) to false
        else -> resolvedDoc.source.orEmpty().encodeToByteArray() to false
    }
    return withContext(Dispatchers.Default) {
        val mime = sniffImageMime(bytes, resolvedDoc.mime)
        val name = if (actualPreview) "${resolvedDoc.name.substringBeforeLast('.')}-preview.${imageExtensionForMime(mime)}" else resolvedDoc.name
        val asset = MediaAsset(name, mime, bytes)
        if (resolvedDoc.isRasterImage || resolvedDoc.isPdf) return@withContext Preview(asset, isPreview = actualPreview)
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
        Preview(asset, text, kind, tier)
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

private enum class Export { SAVE, SHARE, OPEN }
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
        suspend fun shareChooser(view: Intent? = null) =
            Intent.createChooser(media.shareIntent(original, view?.data), context.getString(R.string.action_share))
        when (which) {
            Export.SAVE -> {
                saving = original to action
                saver.launch(media.createDocumentIntent(original))
            }
            Export.SHARE -> context.startActivity(shareChooser())
            Export.OPEN -> {
                val intent = media.openIntent(original)
                if (intent.resolveActivity(context.packageManager) == null) {
                    // Package visibility can hide viewers from our query. Let the chooser offer them alongside sharing.
                    context.startActivity(shareChooser(intent).putExtra(Intent.EXTRA_ALTERNATE_INTENTS, arrayOf(intent)))
                } else try {
                    context.startActivity(Intent.createChooser(intent, context.getString(R.string.attachment_open_other_app)))
                } catch (_: ActivityNotFoundException) {
                    context.startActivity(shareChooser(intent))
                }
            }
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
    var errorText by mutableIntStateOf(R.string.error_action_failed)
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
            } catch (e: Exception) {
                errorText = if (e is AssetUnavailable) R.string.attachment_unavailable else R.string.error_action_failed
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

private data class GalleryImage(val media: MediaAsset, val preview: Boolean)
private enum class DecodeFailure { PREVIEW, ORIGINAL }

@Composable
private fun ImageGallery(gallery: List<Document>, browser: AttachmentBrowser, mac: MacRuntimeState, export: ExportFile) {
    val cache = remember { mutableStateMapOf<Int, GalleryImage>() }
    val resolvedDocs = remember { mutableStateMapOf<Int, Document>() }
    val failures = remember { mutableStateMapOf<Int, DecodeFailure>() }
    val pagerState = rememberPagerState(initialPage = browser.current.coerceIn(0, gallery.lastIndex)) { gallery.size }
    val currentIndex = pagerState.settledPage
    val doc = resolvedDocs[currentIndex] ?: gallery[currentIndex]
    val unsupported = failures[currentIndex] == DecodeFailure.ORIGINAL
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
            cache.keys.removeAll { page -> abs(page - currentIndex) > 1 }
        }
    }
    LaunchedEffect(browser.current) {
        val page = browser.current.coerceIn(0, gallery.lastIndex)
        if (page != pagerState.settledPage) pagerState.scrollToPage(page)
    }

    val action = key(currentIndex) {
        val scope = rememberCoroutineScope()
        remember { ViewerAction(scope) }
    }
    fun original(exportAs: Export?) {
        action.start {
            val media = cache[currentIndex]?.takeUnless { it.preview }?.media
                ?: readDocument(doc, browser, mac, preview = false).media
                    .also { cache[currentIndex] = GalleryImage(it, preview = false) }
            if (exportAs != null) export(exportAs, media, action)
        }
    }

    CompositionLocalProvider(LocalContentColor provides Color.White) {
        Box(Modifier.fillMaxSize()) {
            Box(Modifier.matchParentSize().graphicsLayer {
                alpha = 1f - 0.65f * (dismissOffsetY / fadeDistance).coerceIn(0f, 1f)
            }.background(Color.Black))
            HorizontalPager(
                state = pagerState, beyondViewportPageCount = 1,
                userScrollEnabled = unsupported || (tool == ImageTool.Zoom && !currentPageZoomed),
                modifier = Modifier.fillMaxSize().testTag("image_gallery_pager"),
            ) { index ->
                val item = resolvedDocs[index] ?: gallery[index]
                val data = cache[index]
                val failure = failures[index]
                val active = index == currentIndex
                if (data == null) {
                    val wantPreview = failure == null && mac.caps.assetPreview && (item.asset?.preview == true || item.lazyDocImage != null)
                    GalleryLoading(item, browser, mac, wantPreview, fallback = failure == DecodeFailure.PREVIEW,
                        onToggleChrome = { chromeVisible = !chromeVisible }) { resolved, media, usedPreview ->
                        if (resolved != item) resolvedDocs[index] = resolved
                        cache[index] = GalleryImage(media, usedPreview)
                    }
                } else if (failure == DecodeFailure.ORIGINAL) {
                    UnsupportedImage(item, data.media, enabled = active && !action.busy, export = ::original)
                } else {
                    ImageAnnotations(
                        item, data.media.bytes, if (active) currentMarks else item.imageMarks(browser.editor),
                        annotations.takeIf { active }, onToggleChrome = { chromeVisible = !chromeVisible },
                        onDecodeFailed = {
                            if (data.preview) {
                                failures[index] = DecodeFailure.PREVIEW
                                cache.remove(index)
                            } else {
                                failures[index] = DecodeFailure.ORIGINAL
                            }
                        },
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
            AnimatedVisibility(chromeVisible || unsupported, Modifier.align(Alignment.TopCenter), enter = fadeIn(), exit = fadeOut()) {
                GalleryHeader(doc, currentIndex, gallery.size, browser.depth > 0, browser::back,
                    cache[currentIndex]?.preview == true, cache[currentIndex] != null, action, ::original)
            }
            if (!unsupported && (editor != null || currentMarks.isNotEmpty())) {
                AnimatedVisibility(chromeVisible, Modifier.align(Alignment.BottomCenter), enter = fadeIn(), exit = fadeOut()) {
                    ImageAnnotationBar(annotations, currentMarks, doc.target, editor)
                }
            }
            if (!unsupported && editor != null) {
                ImageMarkDialog(annotations, currentMarks, requireNotNull(doc.target), editor)
            }
        }
    }
}

@Composable
private fun GalleryLoading(
    doc: Document, browser: AttachmentBrowser, mac: MacRuntimeState, preview: Boolean, fallback: Boolean,
    onToggleChrome: () -> Unit, loaded: (Document, MediaAsset, Boolean) -> Unit,
) {
    val context = LocalContext.current
    val file = doc.asset
    var retry by remember { mutableIntStateOf(0) }
    var error by remember(retry) { mutableStateOf<String?>(null) }
    val unavailable = file?.gone == true || file?.tooLarge == true
    LaunchedEffect(preview, retry) {
        if (unavailable) return@LaunchedEffect
        try {
            val resolved = resolveDocument(doc, browser, mac)
            val wantPreview = preview && resolved.asset?.preview == true && mac.caps.assetPreview
            val result = readDocument(resolved, browser, mac, wantPreview)
            loaded(resolved, result.media, result.isPreview)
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
        } else if (fallback) {
            Row(Modifier.background(Color.Black.copy(alpha = 0.75f), CircleShape)
                .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator(Modifier.size(16.dp), color = Color.White, strokeWidth = 2.dp)
                Text(stringResource(R.string.attachment_loading_original_fallback), style = MaterialTheme.typography.labelMedium)
            }
        } else {
            CircularProgressIndicator(Modifier.size(32.dp), color = Color.White.copy(alpha = 0.8f), strokeWidth = 2.dp)
        }
    }
}

@Composable
private fun UnsupportedImage(doc: Document, asset: MediaAsset, enabled: Boolean, export: (Export) -> Unit) {
    val thumb = rememberThumbnail(doc.asset?.thumb)
    val size = Formatter.formatShortFileSize(LocalContext.current, asset.bytes.size.toLong())
    Box(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp).padding(top = 72.dp, bottom = 16.dp),
        contentAlignment = Alignment.Center) {
        Surface(Modifier.widthIn(max = 360.dp).fillMaxWidth(), shape = RoundedCornerShape(20.dp),
            color = Color(0xFF1A1D24), contentColor = Color.White) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (thumb != null) {
                    AsyncImage(thumb, null, Modifier.fillMaxWidth().height(112.dp), contentScale = ContentScale.Fit)
                } else {
                    Icon(Icons.Rounded.Image, null, Modifier.size(52.dp), tint = Color.White.copy(alpha = 0.48f))
                }
                Text(doc.name, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text("${imageFormatLabel(asset.mime)} · $size", style = MaterialTheme.typography.labelMedium,
                    color = Color.White.copy(alpha = 0.68f))
                Text(stringResource(R.string.attachment_format_unsupported), textAlign = TextAlign.Center,
                    style = MaterialTheme.typography.bodyMedium)
                Button({ export(Export.SAVE) }, Modifier.fillMaxWidth(), enabled = enabled,
                    colors = ButtonDefaults.buttonColors(containerColor = Color.White, contentColor = Color.Black)) {
                    Icon(Icons.Rounded.Download, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.action_save))
                }
                FilledTonalButton({ export(Export.OPEN) }, Modifier.fillMaxWidth(), enabled = enabled,
                    colors = ButtonDefaults.filledTonalButtonColors(containerColor = Color(0xFF343842), contentColor = Color.White)) {
                    Icon(Icons.AutoMirrored.Rounded.OpenInNew, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.attachment_open_other_app))
                }
            }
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
                    Text(stringResource(action.errorText), style = MaterialTheme.typography.labelMedium)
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
            content = readDocument(doc, browser, mac, preview = false)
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
    val pdfState = if (doc.isPdf) remember { PdfViewState() } else null
    val background = when {
        pdfState == null -> MaterialTheme.colorScheme.background
        isSystemInDarkTheme() -> Color(0xFF14161B)
        else -> MaterialTheme.colorScheme.surfaceContainerHigh
    }
    CompositionLocalProvider(LocalPageSearch provides search, LocalContentColor provides MaterialTheme.colorScheme.onBackground) {
        val inset = if (pdfState == null) Modifier.padding(horizontal = 10.dp, vertical = 6.dp) else Modifier
        Column(Modifier.fillMaxSize().background(background).safeDrawingPadding().imePadding().then(inset)) {
            val header = if (pdfState != null) Modifier.padding(horizontal = 4.dp)
                else Modifier.background(MaterialTheme.colorScheme.surfaceContainerLow, MaterialTheme.shapes.large)
            Row(header.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                ViewerBackButton(browser.depth > 0 && !search.visible, back)
                Column(Modifier.weight(1f)) {
                    Text(doc.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (pdfState != null && pdfState.pageCount > 0) {
                        Text("${pdfState.currentPage + 1} / ${pdfState.pageCount}", Modifier.testTag("pdf_page_indicator"),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"))
                    }
                }
                if (data?.text != null) IconButton(onClick = { search.visible = true }) {
                    Icon(Icons.Rounded.Search, stringResource(R.string.action_find))
                }
                if (data != null) ExportButtons(!action.busy) { which -> action.start { export(which, data.media, action) } }
            }
            PageFindBar(search)
            action.retry?.let { again ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(action.errorText), Modifier.weight(1f), color = MaterialTheme.colorScheme.error)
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
                pdfState != null -> PdfPreview(data.media.bytes, pdfState, body)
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

private class PdfViewState {
    val list = LazyListState()
    var zoom by mutableFloatStateOf(1f)
        private set
    var pan by mutableStateOf(Offset.Zero)
        private set
    val zoomed by derivedStateOf { zoom > 1.01f }
    val pageCount by derivedStateOf { list.layoutInfo.totalItemsCount }
    val currentPage by derivedStateOf {
        val layout = list.layoutInfo
        val center = (layout.viewportStartOffset + layout.viewportEndOffset) / 2f - pan.y / zoom
        // Measure distance to the page bounds so gaps and mixed page sizes work too.
        layout.visibleItemsInfo.minByOrNull {
            abs(center - (it.offset + it.size / 2f)) - it.size / 2f
        }?.index ?: 0
    }

    private var center = Offset.Zero
    private var animation: Job? = null

    fun resize(width: Int, height: Int) {
        center = Offset(width / 2f, height / 2f)
        pan = clamp(pan)
    }

    private fun clamp(offset: Offset): Offset {
        val limit = center * (zoom - 1f)
        return Offset(offset.x.coerceIn(-limit.x, limit.x), offset.y.coerceIn(-limit.y, limit.y))
    }

    fun zoomTo(scale: Float, focus: Offset, shift: Offset = Offset.Zero) {
        val previous = zoom
        zoom = scale.coerceIn(1f, 4f)
        val anchor = focus - center
        val requested = anchor - (anchor - pan) * (zoom / previous) + shift
        pan = clamp(requested)
        // Route two-finger vertical overflow to the list just like single-finger panning.
        if (shift.y != 0f && pan.y != requested.y) list.dispatchRawDelta((pan.y - requested.y) / zoom)
    }

    fun drag(delta: Offset) {
        val requested = pan + delta
        pan = clamp(requested)
        // Pass only the excess vertical motion to the list, in unscaled pixels.
        if (pan.y != requested.y) list.dispatchRawDelta((pan.y - requested.y) / zoom)
    }

    fun cancelAnimation() = animation?.cancel()

    fun animateZoom(scope: CoroutineScope, target: Float, focus: Offset = center) {
        cancelAnimation()
        animation = scope.launch {
            animate(zoom, target, animationSpec = tween(220)) { value, _ -> zoomTo(value, focus) }
        }
    }
}

private fun Modifier.pdfGestures(state: PdfViewState, scope: CoroutineScope) = onSizeChanged {
    state.resize(it.width, it.height)
}.pointerInput(state) {
    detectTapGestures(onDoubleTap = { point -> state.animateZoom(scope, if (state.zoomed) 1f else 2f, point) })
}.pointerInput(state) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        state.cancelAnimation()
        var dragging = false
        while (true) {
            // Intercept pinches before LazyColumn sees the drag. At 1x it owns single-finger scrolling.
            val event = awaitPointerEvent(PointerEventPass.Initial)
            if (event.changes.none { it.pressed }) break
            if (event.changes.size > 1) {
                if (event.changes.count { it.pressed && it.previousPressed } >= 2) {
                    state.zoomTo(state.zoom * event.calculateZoom(),
                        event.calculateCentroid(useCurrent = false), event.calculatePan())
                }
                dragging = true
                event.changes.forEach { it.consume() }
            } else if (state.zoomed) {
                val change = event.changes.first()
                if (!dragging && (change.position - down.position).getDistance() <= viewConfiguration.touchSlop) continue
                dragging = true
                state.drag(change.positionChange())
                change.consume()
            }
        }
    }
}

@Composable
private fun PdfPreview(bytes: ByteArray, state: PdfViewState, modifier: Modifier) {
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
        else -> BoxWithConstraints(modifier.clipToBounds()) {
            val width = minOf((constraints.maxWidth * 1.5f).roundToInt(), 2048)
            LazyColumn(
                modifier = Modifier.fillMaxSize().pdfGestures(state, scope).graphicsLayer {
                    scaleX = state.zoom
                    scaleY = state.zoom
                    translationX = state.pan.x
                    translationY = state.pan.y
                },
                state = state.list,
                verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(start = 12.dp, top = 12.dp, end = 12.dp, bottom = 76.dp),
            ) {
                items(pdf.count) { index ->
                    var image by remember(pdf, index, width) { mutableStateOf<ImageBitmap?>(null) }
                    DisposableEffect(pdf, index, width) {
                        val render = pdf.scope.launch { image = pdf.render(index, width) }
                        onDispose { render.cancel() }
                    }
                    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(10.dp),
                        color = Color.White, shadowElevation = 2.dp) {
                        val bitmap = image
                        if (bitmap == null) {
                            Box(Modifier.fillMaxWidth().aspectRatio(0.71f),
                                contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp)) }
                        } else {
                            Image(
                                bitmap, null,
                                Modifier.fillMaxWidth().aspectRatio(bitmap.width.toFloat() / bitmap.height)
                                    .testTag("pdf_page_image_$index"),
                                contentScale = ContentScale.FillWidth,
                            )
                        }
                    }
                }
            }
            val showReset by remember(state) { derivedStateOf { state.zoom > 1.05f } }
            Row(Modifier.align(Alignment.BottomCenter).padding(bottom = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Surface(shape = CircleShape, color = Color(0xDD1A1D24), contentColor = Color.White) {
                    Text(stringResource(R.string.attachment_pdf_page, state.currentPage + 1, pdf.count),
                        Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                        style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"))
                }
                if (showReset) {
                    Surface(onClick = { state.animateZoom(scope, 1f) }, shape = CircleShape,
                        color = Color(0xDD1A1D24), contentColor = Color.White) {
                        Text(stringResource(R.string.attachment_pdf_zoom_reset),
                            Modifier.padding(horizontal = 14.dp, vertical = 9.dp), style = MaterialTheme.typography.labelMedium)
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
    val rich = data.tier == PreviewLimits.Tier.RICH || svg
    var rendered by remember { mutableStateOf(rich && doc.lines == null && entry?.viewMode != TextAnnotationViewMode.RAW) }
    var wrap by remember { mutableStateOf(true) }
    val markup = remember(text, data.kind, svg) {
        if (svg) {
            val encoded = android.util.Base64.encodeToString(data.media.bytes, android.util.Base64.NO_WRAP)
            """<meta name="viewport" content="width=device-width"><img style="width:100%;height:94vh;object-fit:contain"
                src="data:image/svg+xml;base64,$encoded">"""
        } else if (data.kind == PreviewLimits.Kind.DIFF) {
            val ticks = Regex("`+").findAll(text).maxOfOrNull { it.value.length } ?: 0
            val fence = "`".repeat(maxOf(3, ticks + 1))
            "${fence}diff\n$text\n$fence"
        } else text
    }
    LaunchedEffect(entry) {
        if (rendered && entry != null) search.findQuote(entry)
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
            !rendered -> SourcePreview(
                text, doc.lines, editor?.takeIf { mac.caps.attachmentAnnotations && !html }, target, search, body, wrap,
                filename = doc.name,
                language = when (data.kind) {
                    PreviewLimits.Kind.MARKDOWN -> "markdown"
                    PreviewLimits.Kind.HTML -> "html"
                    PreviewLimits.Kind.DIFF -> "diff"
                    else -> null
                },
                jumpEntry = entry,
                includeRenderedNotes = !rich,
            )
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

private fun PageSearch.findQuote(entry: TextAttachmentEntry) {
    visible = true
    search(entry.quote, true)
}

private fun RequestEditor.canAddSourceNote(target: AttachmentAnnotationTarget, quote: String) =
    quote.isNotBlank() && quote.codePointCount(0, quote.length) <= MAX_QUOTE_CHARS &&
        (group(target)?.count ?: 0) < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET &&
        draft.annotationCount < MAX_TOTAL_ANNOTATIONS

@Composable
private fun SourcePreview(
    text: String, lines: LongRange?, editor: RequestEditor?, target: AttachmentAnnotationTarget?,
    search: PageSearch, modifier: Modifier, wrap: Boolean, filename: String, language: String?,
    jumpEntry: TextAttachmentEntry?, includeRenderedNotes: Boolean = false,
) {
    var webFailed by remember(text) { mutableStateOf(!supportsWebBridge()) }
    if (webFailed) {
        LaunchedEffect(jumpEntry) { if (jumpEntry != null) search.findQuote(jumpEntry) }
        FallbackSourcePreview(text, lines, editor, target, search, modifier, wrap)
        return
    }
    val find = rememberWebSearch()
    val entries = (target?.let { editor?.group(it) } as? AttachmentAnnotationGroup.Text)?.entries.orEmpty()
    val notes = remember(entries, includeRenderedNotes) {
        // Older Compose notes kept literal whitespace; plain code files previously saved RENDERED notes.
        val whitespace = Regex("""\s+""")
        entries.mapIndexedNotNull { index, entry ->
            if (!includeRenderedNotes && entry.viewMode != TextAnnotationViewMode.RAW) null
            else SourceNote(index + 1, entry.start ?: 0, entry.end ?: 0, entry.quote.trim().replace(whitespace, " "))
        }
    }
    var selection by remember(text) { mutableStateOf<SourceSelection?>(null) }
    var pending by remember(text) { mutableStateOf<SourceSelection?>(null) }
    fun editNote(id: Int) {
        val note = notes.find { it.id == id } ?: return
        val entry = entries[id - 1]
        pending = SourceSelection(note.start, note.end, entry.quote,
            entry.lineStart ?: 1, entry.lineEnd ?: entry.lineStart ?: 1, id)
    }
    fun annotate(anchor: SourceSelection) {
        val overlap = anchor.overlapId
        if (overlap != null) editNote(overlap)
        else if (editor != null && target != null && editor.canAddSourceNote(target, anchor.quote)) pending = anchor
    }
    Column(modifier) {
        if (editor != null && target != null) selection?.let { anchor ->
            FilledTonalButton(
                onClick = { annotate(anchor) },
                enabled = anchor.overlapId != null || editor.canAddSourceNote(target, anchor.quote),
            ) { Text(stringResource(R.string.action_add_annotation)) }
        }
        SourceWebView(
            text = text, filename = filename, language = language, lines = lines, wrap = wrap,
            annotatable = editor != null && target != null, notes = notes,
            pending = pending?.takeIf { it.overlapId == null },
            jumpNoteId = notes.find { entries.getOrNull(it.id - 1) == jumpEntry }?.id,
            findController = find.controller, onFindResult = find.onResult,
            onSelection = { selection = it }, onAddAnnotation = ::annotate, onNoteTap = ::editNote,
            onFailed = { webFailed = true },
            modifier = Modifier.weight(1f).fillMaxWidth().then(find.modifier),
        )
    }
    if (editor != null && target != null) pending?.let { anchor ->
        val index = anchor.overlapId?.minus(1)
        val entry = index?.let { entries.getOrNull(it) } ?: TextAttachmentEntry(
            anchor.quote, "", TextAnnotationViewMode.RAW, lineStart = anchor.lineStart, lineEnd = anchor.lineEnd,
            start = anchor.start, end = anchor.end,
        )
        TextEntryDialog(editor, target, entry, index) {
            pending = null
            selection = null
        }
    }
}

@Composable
private fun FallbackSourcePreview(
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
            }, enabled = editor.canAddSourceNote(target, quote)) { Text(stringResource(R.string.action_add_annotation)) }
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
