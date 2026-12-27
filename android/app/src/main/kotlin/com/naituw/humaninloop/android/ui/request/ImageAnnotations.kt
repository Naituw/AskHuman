package com.naituw.humaninloop.android.ui.request

import android.graphics.ImageDecoder
import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.nio.ByteBuffer
import kotlin.math.abs
import kotlin.math.roundToInt

private enum class ImageTool(val label: Int) {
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

private fun DrawScope.drawMark(mark: ImageMark, active: Boolean) {
    fun point(x: Double, y: Double) = Offset(x.toFloat() * size.width, y.toFloat() * size.height)
    val color = if (active) Color(0xFF1464CB) else Color(0xFFD62436)
    val width = 2.5.dp.toPx()
    val anchor = when (val g = mark.geometry) {
        is ImageMarkGeometry.Box -> {
            val start = point(g.x, g.y)
            drawRect(color, start, androidx.compose.ui.geometry.Size(g.w.toFloat() * size.width,
                g.h.toFloat() * size.height), style = Stroke(width))
            start
        }
        is ImageMarkGeometry.Arrow -> {
            val start = point(g.x1, g.y1)
            val end = point(g.x2, g.y2)
            drawLine(color, start, end, width)
            val stem = end - start
            val head = stem / stem.getDistance().coerceAtLeast(1f) * 11.dp.toPx()
            val wing = Offset(-head.y, head.x) * 0.55f
            drawLine(color, end, end - head + wing, width)
            drawLine(color, end, end - head - wing, width)
            start
        }
        is ImageMarkGeometry.Pin -> point(g.x, g.y)
    }
    val radius = 11.dp.toPx()
    val badge = Offset(anchor.x.coerceIn(radius, maxOf(radius, size.width - radius)),
        anchor.y.coerceIn(radius, maxOf(radius, size.height - radius)))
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

@Composable
internal fun ImageAnnotations(document: Document, bytes: ByteArray, editor: RequestEditor?, modifier: Modifier) {
    var image by remember(bytes) { mutableStateOf<ImageBitmap?>(null) }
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
    val target = document.target
    val marks = (target?.let { editor?.group(it) } as? AttachmentAnnotationGroup.Image)?.marks ?: document.marks
    var tool by remember { mutableStateOf(ImageTool.Zoom) }
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var drawing by remember { mutableStateOf<ImageMarkGeometry?>(null) }
    var pending by remember { mutableStateOf<ImageMarkGeometry?>(null) }
    var selected by remember { mutableStateOf(document.jumpIndex) }
    val room = marks.size < MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET &&
        (editor?.draft?.annotationCount ?: 0) < MAX_TOTAL_ANNOTATIONS
    val writable = editor != null && target != null
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        if (writable) {
            Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                ImageTool.entries.forEach { t ->
                    AttachmentToolChip(tool == t, { tool = t }, stringResource(t.label), enabled = room || t == ImageTool.Zoom)
                }
                IconButton(onClick = {
                    editor.update(AttachmentAnnotationGroup.Image(target, marks.dropLast(1)))
                    selected = null
                }, enabled = marks.isNotEmpty()) { Icon(Icons.AutoMirrored.Rounded.Undo, stringResource(R.string.action_revert)) }
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth().clipToBounds(), contentAlignment = Alignment.Center) {
            val bitmap = image
            if (bitmap == null) {
                if (failed) Text(stringResource(R.string.attachment_no_preview)) else CircularProgressIndicator()
            } else {
                Canvas(Modifier.aspectRatio(bitmap.width.toFloat() / bitmap.height)
                    .graphicsLayer(scaleX = zoom, scaleY = zoom, translationX = pan.x, translationY = pan.y)
                    .pointerInput(tool, room) {
                        fun relative(p: Offset) = Offset((p.x / size.width).coerceIn(0f, 1f), (p.y / size.height).coerceIn(0f, 1f))
                        when {
                            tool == ImageTool.Zoom -> detectTransformGestures { centroid, delta, factor, _ ->
                                val scale = (zoom * factor).coerceIn(1f, 6f)
                                val origin = Offset(size.width / 2f, size.height / 2f)
                                val offset = pan + delta * zoom + (centroid - origin) * (zoom - scale)
                                val limit = origin * (scale - 1f)
                                pan = Offset(offset.x.coerceIn(-limit.x, limit.x), offset.y.coerceIn(-limit.y, limit.y))
                                zoom = scale
                            }
                            !room -> Unit
                            tool == ImageTool.Pin -> detectTapGestures { pending = geometry(tool, relative(it), relative(it)) }
                            else -> {
                                var start = Offset.Zero
                                detectDragGestures(onDragStart = { start = relative(it) },
                                    onDragEnd = { pending = drawing; drawing = null },
                                    onDragCancel = { drawing = null }) { change, _ ->
                                    change.consume()
                                    drawing = geometry(tool, start, relative(change.position))
                                }
                            }
                        }
                    }) {
                    drawImage(bitmap, dstSize = IntSize(size.width.roundToInt(), size.height.roundToInt()))
                    marks.forEachIndexed { i, mark -> drawMark(mark, selected == i) }
                    (drawing ?: pending)?.let { drawMark(ImageMark(marks.size + 1, it), true) }
                }
            }
        }
        Row(Modifier.horizontalScroll(rememberScrollState())) {
            marks.forEachIndexed { i, mark ->
                TextButton(onClick = { selected = i }) { Text("#${mark.number} ${mark.note.orEmpty()}") }
            }
        }
    }
    pending?.let { shape ->
        NoteDialog(stringResource(R.string.annotation_mark_number, marks.size + 1), "", "", false, { pending = null }) { note ->
            if (target != null) editor?.update(AttachmentAnnotationGroup.Image(target,
                marks + ImageMark(marks.size + 1, shape, note.ifEmpty { null })))
            pending = null
            tool = ImageTool.Zoom
            selected = marks.size
        }
    }
}
