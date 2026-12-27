package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.webview.*
import com.naituw.humaninloop.protocol.*
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.*

private val overlayJson = Json { ignoreUnknownKeys = true }

private fun JsonObject.pickedEntry(number: Int): HtmlAnnotationEntry? {
    val kind = this["type"].string()?.removePrefix("ah-html-pick-") ?: return null
    val body = JsonObject(this + mapOf("kind" to JsonPrimitive(kind), "number" to JsonPrimitive(number)))
    return try {
        overlayJson.decodeFromJsonElement<HtmlAnnotationEntry>(body)
    } catch (_: SerializationException) {
        null
    }
}

@Composable
internal fun HtmlAnnotations(document: Document, source: String, editor: RequestEditor?, modifier: Modifier) {
    val target = document.target
    val group = target?.let { editor?.group(it) } as? AttachmentAnnotationGroup.Html
    val entries = group?.entries.orEmpty()
    var selected by remember { mutableStateOf<HtmlAnnotationEntry?>(null) }
    var viewport by remember { mutableStateOf(group?.viewport) }
    var active by remember { mutableStateOf(document.jumpIndex?.plus(1)) }
    var tool by remember { mutableStateOf(if (document.elementTool) HtmlAnnotationTool.ELEMENT else HtmlAnnotationTool.BROWSE) }
    var focusRequest by remember { mutableIntStateOf(0) }
    val annotations = HtmlAnnotationState(tool, readonly = editor == null || target == null, entries = entries,
        activeNumber = active, totalCount = editor?.draft?.annotationCount ?: 0, focusRequest = focusRequest)
    val find = rememberWebSearch()
    Column(modifier) {
        if (editor != null && target != null) {
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                HtmlAnnotationTool.entries.forEach { item ->
                    val label = when (item) {
                        HtmlAnnotationTool.BROWSE -> R.string.annotation_browse
                        HtmlAnnotationTool.ELEMENT -> R.string.annotation_element
                        HtmlAnnotationTool.AREA -> R.string.annotation_area
                        HtmlAnnotationTool.TEXT -> R.string.annotation_text
                    }
                    val selectedTool = if (annotations.canPick) tool else HtmlAnnotationTool.BROWSE
                    AttachmentToolChip(selectedTool == item, { tool = item }, stringResource(label),
                        enabled = annotations.canPick || item == HtmlAnnotationTool.BROWSE)
                }
                TextButton(onClick = {
                    active = (active ?: 0) % entries.size + 1
                    focusRequest++
                }, enabled = entries.isNotEmpty()) { Text(stringResource(R.string.request_annotations_count, entries.size)) }
            }
        }
        HtmlAnnotatorView(
            source, Modifier.weight(1f).fillMaxWidth().then(find.modifier),
            annotations = annotations,
            initialSelection = document.selection, findController = find.controller,
        ) { event ->
            when (event["type"].string()) {
                "ah-html-pick-element", "ah-html-pick-text", "ah-html-pick-area" -> {
                    selected = event.pickedEntry(entries.size + 1)
                    val size = event["viewport"] as? JsonObject
                    val width = size?.get("width").int()
                    val height = size?.get("height").int()
                    if (width != null && height != null) viewport = HtmlViewport(width, height)
                }
                "ah-html-badge-click" -> selected = entries.find { it.number.toString() == event["id"].string() }
                "ah-html-find-result" -> find.onResult(event)
            }
        }
    }
    val picked = selected ?: return
    if (target == null || editor == null) return
    fun commit(items: List<HtmlAnnotationEntry>) {
        editor.update(AttachmentAnnotationGroup.Html(target, items.mapIndexed { i, e -> e.withNote(i + 1) }, viewport))
        selected = null
        active = picked.number.takeIf { it <= items.size }
        tool = HtmlAnnotationTool.BROWSE
    }
    NoteDialog(stringResource(R.string.annotation_html_number, picked.number), picked.summary(), picked.note.orEmpty(),
        picked is HtmlAnnotationEntry.Text, { selected = null },
        delete = if (picked in entries) ({ commit(entries - picked) }) else null) { note ->
        val updated = picked.withNote(note = note.ifEmpty { null })
        commit(if (picked in entries) entries.map { if (it == picked) updated else it } else entries + updated)
    }
}
