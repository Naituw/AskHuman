package com.naituw.humaninloop.android.ui.request

import android.graphics.ImageDecoder
import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.center
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.toSize
import coil.compose.AsyncImage
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.nio.ByteBuffer
import kotlin.math.abs
import kotlin.math.roundToInt

internal enum class ImageTool(val label: Int) {
    Zoom(R.string.annotation_zoom), Box(R.string.annotation_box),
    Arrow(R.string.annotation_arrow), Pin(R.string.annotation_pin),
}

private fun geometry(tool: ImageTool, a: Offset, b: Offset): ImageMarkGeometry? {
    val x = a.x.toDouble()
    val y = a.y.toDouble()
    val endX = b.x.toDouble()
    val endY = b.y.toDouble()
    return when (tool) {
        ImageTool.Zoom -> null
        ImageTool.Pin -> ImageMarkGeometry.Pin(x, y)
        ImageTool.Box -> ImageMarkGeometry.Box(minOf(x, endX), minOf(y, endY), abs(endX - x), abs(endY - y))
            .takeIf { it.w > 0.002 && it.h > 0.002 }
        ImageTool.Arrow -> ImageMarkGeometry.Arrow(x, y, endX, endY).takeIf { (a - b).getDistance() > 0.005f }
    }
}

internal fun Document.imageMarks(editor: RequestEditor): List<ImageMark> =
    (target?.let { editor.group(it) } as? AttachmentAnnotationGroup.Image)?.marks ?: marks

internal class ImageAnnotationState(initialIndex: Int?) {
    var tool by mutableStateOf(ImageTool.Zoom)
    var selectedMarkIndex by mutableStateOf(initialIndex)
    var editing by mutableStateOf(false)
    var pending by mutableStateOf<ImageMarkGeometry?>(null)

    fun select(index: Int, writable: Boolean) {
        selectedMarkIndex = index
        tool = ImageTool.Zoom
        editing = writable
    }
}

@Composable
private fun MarkChip(label: String, active: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    val background = if (active) Color.White else Color.White.copy(alpha = 0.12f)
    Text(label, Modifier.clip(CircleShape).background(background).semantics { selected = active }
        .clickable(enabled = enabled, onClick = onClick).padding(horizontal = 12.dp, vertical = 8.dp),
        color = when {
            active -> Color.Black
            enabled -> Color.White
            else -> Color.White.copy(alpha = 0.45f)
        }, style = MaterialTheme.typography.labelMedium)
}

@Composable
internal fun ImageAnnotationBar(
    state: ImageAnnotationState, marks: List<ImageMark>, target: AttachmentAnnotationTarget?, editor: RequestEditor?,
) {
    Surface(Modifier.navigationBarsPadding().imePadding().padding(horizontal = 12.dp, vertical = 10.dp),
        shape = RoundedCornerShape(24.dp), color = Color(0xD9181A20), contentColor = Color.White) {
        Column(Modifier.padding(6.dp), horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (editor != null && target != null) {
                val room = marks.size < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET &&
                    editor.draft.annotationCount < MAX_TOTAL_ANNOTATIONS
                Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    ImageTool.entries.forEach { tool ->
                        MarkChip(stringResource(tool.label), state.tool == tool, room || tool == ImageTool.Zoom) {
                            state.tool = tool
                            state.selectedMarkIndex = null
                        }
                    }
                    IconButton(onClick = {
                        editor.update(AttachmentAnnotationGroup.Image(target, marks.dropLast(1)))
                        state.selectedMarkIndex = null
                    }, enabled = marks.isNotEmpty(), modifier = Modifier.size(36.dp)) {
                        Icon(Icons.AutoMirrored.Rounded.Undo, stringResource(R.string.action_revert), Modifier.size(20.dp))
                    }
                }
            } else {
                state.selectedMarkIndex?.let { marks.getOrNull(it) }?.let { mark ->
                    Row(Modifier.padding(start = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(mark.note ?: stringResource(R.string.annotation_mark_number, mark.number),
                            Modifier.weight(1f, fill = false).heightIn(max = 140.dp).verticalScroll(rememberScrollState()),
                            style = MaterialTheme.typography.bodyMedium)
                        IconButton({ state.selectedMarkIndex = null }, Modifier.size(36.dp)) {
                            Icon(Icons.Rounded.Close, stringResource(R.string.action_close), Modifier.size(18.dp))
                        }
                    }
                }
            }
            if (marks.isNotEmpty()) {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    marks.forEachIndexed { index, mark ->
                        MarkChip("#${mark.number}", state.selectedMarkIndex == index) { state.select(index, editor != null) }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ImageMarkDialog(
    state: ImageAnnotationState, marks: List<ImageMark>, target: AttachmentAnnotationTarget, editor: RequestEditor,
) {
    val shape = state.pending
    val index = state.selectedMarkIndex
    val existing = if (state.editing && index != null) marks.getOrNull(index) else null
    if (shape == null && existing == null) return

    fun dismiss() {
        state.editing = false
        state.pending = null
    }
    fun commit(items: List<ImageMark>, selection: Int?) {
        editor.update(AttachmentAnnotationGroup.Image(target, items))
        state.selectedMarkIndex = selection
        state.tool = ImageTool.Zoom
        dismiss()
    }
    NoteDialog(stringResource(R.string.annotation_mark_number, existing?.number ?: (marks.size + 1)),
        "", existing?.note.orEmpty(), false, ::dismiss, delete = existing?.let {
            { commit(marks.filterIndexed { i, _ -> i != index }.mapIndexed { i, mark -> mark.copy(number = i + 1) }, null) }
        }) { text ->
        val note = text.ifEmpty { null }
        if (shape != null) {
            commit(marks + ImageMark(marks.size + 1, shape, note), marks.size)
        } else {
            commit(marks.mapIndexed { i, mark -> if (i == index) mark.copy(note = note) else mark }, index)
        }
    }
}

private class ImageTransform(private val viewport: Size, image: Size) {
    private val fitted = image * minOf(viewport.width / image.width, viewport.height / image.height)
    var zoom by mutableFloatStateOf(1f)
        private set
    private var pan by mutableStateOf(Offset.Zero)
    val zoomed get() = zoom > 1.01f
    private val limitX get() = ((fitted.width * zoom - viewport.width) / 2f).coerceAtLeast(0f)
    private val limitY get() = ((fitted.height * zoom - viewport.height) / 2f).coerceAtLeast(0f)
    val atHorizontalEdge get() = abs(pan.x) >= limitX
    val imageRect: Rect get() {
        val size = fitted * zoom
        return Rect(viewport.center + pan - size.center, size)
    }

    private fun clamp(offset: Offset) = Offset(offset.x.coerceIn(-limitX, limitX), offset.y.coerceIn(-limitY, limitY))

    fun zoomTo(next: Float, focus: Offset, delta: Offset = Offset.Zero) {
        val old = zoom
        zoom = next.coerceIn(1f, 6f)
        val fromCenter = focus - viewport.center
        pan = clamp(fromCenter - (fromCenter - pan) * (zoom / old) + delta)
    }

    fun panBy(delta: Offset): Boolean {
        val next = clamp(pan + delta)
        if (next.x == pan.x && (next.y == pan.y || abs(delta.x) >= abs(delta.y))) return false
        pan = next
        return true
    }
}

private fun Rect.relative(point: Offset) = Offset(
    ((point.x - left) / width).coerceIn(0f, 1f),
    ((point.y - top) / height).coerceIn(0f, 1f),
)

private fun Rect.point(x: Double, y: Double) = Offset(left + x.toFloat() * width, top + y.toFloat() * height)

private fun Rect.anchor(g: ImageMarkGeometry) = when (g) {
    is ImageMarkGeometry.Box -> point(g.x, g.y)
    is ImageMarkGeometry.Arrow -> point(g.x1, g.y1)
    is ImageMarkGeometry.Pin -> point(g.x, g.y)
}

private fun Rect.badge(g: ImageMarkGeometry, radius: Float): Offset {
    val a = anchor(g)
    return Offset(a.x.coerceIn(minOf(center.x, left + radius), maxOf(center.x, right - radius)),
        a.y.coerceIn(minOf(center.y, top + radius), maxOf(center.y, bottom - radius)))
}

private fun DrawScope.drawMark(rect: Rect, mark: ImageMark, active: Boolean) {
    val color = if (active) Color(0xFF1464CB) else Color(0xFFD62436)
    val width = 2.5.dp.toPx()
    val start = rect.anchor(mark.geometry)
    when (val g = mark.geometry) {
        is ImageMarkGeometry.Box -> drawRect(color, start, Size(g.w.toFloat() * rect.width, g.h.toFloat() * rect.height),
            style = Stroke(width))
        is ImageMarkGeometry.Arrow -> {
            val end = rect.point(g.x2, g.y2)
            drawLine(color, start, end, width)
            val stem = end - start
            val head = stem / stem.getDistance().coerceAtLeast(1f) * 11.dp.toPx()
            val wing = Offset(-head.y, head.x) * 0.55f
            drawLine(color, end, end - head + wing, width)
            drawLine(color, end, end - head - wing, width)
        }
        is ImageMarkGeometry.Pin -> Unit
    }
    val radius = 11.dp.toPx()
    val badge = rect.badge(mark.geometry, radius)
    drawCircle(Color.White, radius + 1.dp.toPx(), badge)
    drawCircle(color, radius, badge)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 12.dp.toPx()
        textAlign = Paint.Align.CENTER
        typeface = Typeface.DEFAULT_BOLD
        this.color = android.graphics.Color.WHITE
    }
    drawContext.canvas.nativeCanvas.drawText(mark.number.toString(), badge.x,
        badge.y - (paint.ascent() + paint.descent()) / 2, paint)
}

private fun Modifier.browseImage(
    transform: ImageTransform, marks: List<ImageMark>, onSelect: (Int) -> Unit, onToggleChrome: () -> Unit,
    onDismissOffset: (Float) -> Unit, onDismiss: () -> Unit,
): Modifier = pointerInput(transform, marks) {
    coroutineScope {
        val scope = this
        var zoomAnimation: Job? = null
        var rebound: Job? = null
        var dismissOffsetY = 0f
        fun moveImage(y: Float) {
            dismissOffsetY = y.coerceAtLeast(0f)
            onDismissOffset(dismissOffsetY)
        }
        fun springBack() {
            rebound = scope.launch {
                animate(dismissOffsetY, 0f, animationSpec = spring()) { value, _ -> moveImage(value) }
            }
        }
        launch(start = CoroutineStart.UNDISPATCHED) {
            detectTapGestures(
                onTap = { point ->
                    val rect = transform.imageRect
                    val radius = 11.dp.toPx()
                    val nearest = marks.indices.minByOrNull { (rect.badge(marks[it].geometry, radius) - point).getDistance() }
                    if (nearest != null && (rect.badge(marks[nearest].geometry, radius) - point).getDistance() <= 28.dp.toPx()) {
                        onSelect(nearest)
                    } else {
                        onToggleChrome()
                    }
                },
                onDoubleTap = { point ->
                    val target = if (transform.zoomed) 1f else 2.5f
                    zoomAnimation = scope.launch {
                        animate(transform.zoom, target, animationSpec = tween(240)) { value, _ ->
                            transform.zoomTo(value, point)
                        }
                    }
                },
            )
        }
        try {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                zoomAnimation?.cancel()
                var pinching = false
                var dragging = false
                var dismissing = false
                var absorbingVertical = false
                while (true) {
                    val event = awaitPointerEvent()
                    if (event.changes.none { it.pressed }) break
                    if (event.changes.size > 1) {
                        if (dismissing) springBack()
                        dismissing = false
                        absorbingVertical = false
                        pinching = true
                        if (event.changes.count { it.pressed && it.previousPressed } >= 2) {
                            transform.zoomTo(transform.zoom * event.calculateZoom(),
                                event.calculateCentroid(useCurrent = false), event.calculatePan())
                        }
                        event.changes.forEach { it.consume() }
                        continue
                    }
                    val change = event.changes.first()
                    if (pinching) {
                        if (transform.zoomed && transform.panBy(change.positionChange())) change.consume()
                        continue
                    }
                    if (change.isConsumed) break
                    val distance = change.position - down.position
                    if (!dragging) {
                        if (distance.getDistance() <= viewConfiguration.touchSlop) continue
                        dragging = true
                        if (!transform.zoomed) {
                            // Leave horizontal motion to the pager; absorb upward vertical motion so tap does not fire.
                            if (abs(distance.x) * 1.15f >= abs(distance.y)) break
                            if (distance.y > 0f) {
                                rebound?.cancel()
                                dismissing = true
                            } else {
                                absorbingVertical = true
                            }
                        }
                    }
                    val delta = change.positionChange()
                    when {
                        dismissing -> {
                            moveImage(distance.y)
                            change.consume()
                        }
                        absorbingVertical -> change.consume()
                        transform.panBy(delta) -> change.consume()
                        // Absorb clamped vertical drags while zoomed so pointer up cannot fire a bogus tap or mark edit.
                        transform.zoomed && abs(delta.y) > abs(delta.x) -> change.consume()
                        // Once a zoomed drag reaches a horizontal edge and yields to the pager, keep yielding for this gesture.
                        else -> break
                    }
                }
                if (dismissing) {
                    if (dismissOffsetY > 130.dp.toPx()) onDismiss() else springBack()
                }
            }
        } finally {
            rebound?.cancel()
            if (dismissOffsetY != 0f) onDismissOffset(0f)
        }
    }
}

@Composable
internal fun ImageAnnotations(
    document: Document, bytes: ByteArray, marks: List<ImageMark>, state: ImageAnnotationState?,
    onToggleChrome: () -> Unit, onSelect: (Int) -> Unit, onZoomChanged: (Boolean, Boolean) -> Unit,
    onDismissOffset: (Float) -> Unit, onDismiss: () -> Unit, imageModifier: Modifier,
) {
    var image by remember { mutableStateOf<ImageBitmap?>(null) }
    var failed by remember(bytes) { mutableStateOf(false) }
    LaunchedEffect(bytes) {
        try {
            image = withContext(Dispatchers.IO) {
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(bytes))) { decoder, info, _ ->
                    val edge = maxOf(info.size.width, info.size.height)
                    if (edge > 4096) {
                        val scale = 4096f / edge
                        decoder.setTargetSize(maxOf(1, (info.size.width * scale).roundToInt()),
                            maxOf(1, (info.size.height * scale).roundToInt()))
                    }
                }.asImageBitmap()
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            failed = true
        }
    }

    var viewport by remember { mutableStateOf(IntSize.Zero) }
    Box(Modifier.fillMaxSize().clipToBounds().onSizeChanged { viewport = it }, contentAlignment = Alignment.Center) {
        val bitmap = image
        if (bitmap == null) {
            if (failed) Text(stringResource(R.string.attachment_no_preview))
            else rememberThumbnail(document.asset?.thumb)?.let {
                AsyncImage(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
            }
            return@Box
        }
        if (viewport == IntSize.Zero) return@Box
        val transform = remember(viewport, bitmap, state) {
            ImageTransform(viewport.toSize(), Size(bitmap.width.toFloat(), bitmap.height.toFloat()))
        }
        var drawing by remember(transform) { mutableStateOf<ImageMarkGeometry?>(null) }
        val toggleLabel = stringResource(R.string.attachment_tap_to_toggle_controls)
        val gestures = when {
            state == null -> Modifier
            state.tool == ImageTool.Zoom -> Modifier
                .semantics { onClick(toggleLabel) { onToggleChrome(); true } }
                .browseImage(transform, marks, onSelect, onToggleChrome, onDismissOffset, onDismiss)
            else -> Modifier.pointerInput(transform, state.tool) {
                val tool = state.tool
                try {
                    awaitEachGesture {
                        val down = awaitFirstDown()
                        val rect = transform.imageRect
                        if (!rect.contains(down.position)) return@awaitEachGesture
                        val start = rect.relative(down.position)
                        down.consume()
                        while (true) {
                            val event = awaitPointerEvent()
                            val change = event.changes.singleOrNull() ?: break
                            if (change.isConsumed) break
                            drawing = geometry(tool, start, rect.relative(change.position))
                            change.consume()
                            if (!change.pressed) {
                                state.pending = drawing
                                break
                            }
                        }
                        drawing = null
                    }
                } finally {
                    drawing = null
                }
            }
        }
        if (state != null) {
            val (zoomed, edge) = remember(transform) {
                derivedStateOf { transform.zoomed to transform.atHorizontalEdge }
            }.value
            SideEffect { onZoomChanged(zoomed, edge) }
        }
        Canvas(Modifier.fillMaxSize().semantics { contentDescription = document.name }
            .then(gestures).then(imageModifier)) {
            val rect = transform.imageRect
            withTransform({
                translate(rect.left, rect.top)
                scale(rect.width / bitmap.width, rect.height / bitmap.height, Offset.Zero)
            }) {
                drawImage(bitmap)
            }
            marks.forEachIndexed { index, mark -> drawMark(rect, mark, state?.selectedMarkIndex == index) }
            (drawing ?: state?.pending)?.let { drawMark(rect, ImageMark(marks.size + 1, it), true) }
        }
    }
}
