@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.webview.MarkdownSelection
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.DraftAnnotation

@Composable
internal fun NoteDialog(
    title: String, quote: String, initial: String, required: Boolean,
    dismiss: () -> Unit, delete: (() -> Unit)? = null, save: (String) -> Unit,
) {
    var text by remember { mutableStateOf(initial) }
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (quote.isNotEmpty()) Text(quote, maxLines = 5, style = MaterialTheme.typography.bodyMedium)
            TonalTextField(text, { if (it.codePointCount(0, it.length) <= MAX_NOTE_CHARS) text = it },
                minLines = 2, maxLines = 7, label = if (required) "Note" else "Note (optional)")
            if (delete != null) TextButton(onClick = delete) { Text("Delete", color = MaterialTheme.colorScheme.error) }
        }
    }, confirmButton = {
        TextButton(onClick = { save(text.trim()) }, enabled = !required || text.isNotBlank()) { Text("Save") }
    }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } })
}

@Composable
internal fun PassageEditor(editor: RequestEditor, anchor: MarkdownSelection, dismiss: () -> Unit) {
    val notes = editor.draft.annotations
    val current = notes.find { it.id == anchor.overlapId }
    fun update(items: List<DraftAnnotation>) {
        editor.save(editor.draft.copy(annotations = items.sortedBy { it.start }))
        dismiss()
    }
    NoteDialog("Passage annotation", anchor.quote, current?.note.orEmpty(), true, dismiss,
        delete = current?.let { { update(notes - it) } }) { text ->
        if (current != null) {
            update(notes - current + current.copy(note = text))
        } else if (notes.size < MAX_ANNOTATIONS && editor.draft.annotationCount < MAX_TOTAL_ANNOTATIONS) {
            val id = (notes.maxOfOrNull { it.id } ?: 0) + 1
            update(notes + DraftAnnotation(id, anchor.start, anchor.end, anchor.quote, text))
        }
    }
}

internal fun DraftAnnotation.anchor() = MarkdownSelection(start, end, quote, id)

internal val AttachmentAnnotationTarget.label get() = when (this) {
    is AttachmentAnnotationTarget.Attachment -> name ?: "Attachment"
    is AttachmentAnnotationTarget.LinkedFile -> name ?: path
    is AttachmentAnnotationTarget.ReplyImage -> filename ?: "Reply image"
    is AttachmentAnnotationTarget.InlineHtml -> label ?: "HTML block ${blockIndex + 1}"
}

internal fun HtmlAnnotationEntry.withNote(number: Int = this.number, note: String? = this.note) = when (this) {
    is HtmlAnnotationEntry.Area -> copy(number = number, note = note)
    is HtmlAnnotationEntry.Element -> copy(number = number, note = note)
    is HtmlAnnotationEntry.Text -> copy(number = number, note = note)
}

internal fun HtmlAnnotationEntry.summary() = when (this) {
    is HtmlAnnotationEntry.Area -> container ?: "Selected area"
    is HtmlAnnotationEntry.Element -> label
    is HtmlAnnotationEntry.Text -> quote
}

private fun AttachmentAnnotationGroup.change(index: Int, note: String?): AttachmentAnnotationGroup = when (this) {
    is AttachmentAnnotationGroup.Text -> copy(entries = entries.mapIndexedNotNull { i, e ->
        if (i == index) note?.let { e.copy(note = it) } else e
    })
    is AttachmentAnnotationGroup.Image -> copy(marks = marks.mapIndexedNotNull { i, m ->
        if (i == index) note?.let { m.copy(note = it.ifEmpty { null }) } else m
    }.mapIndexed { i, m -> m.copy(number = i + 1) })
    is AttachmentAnnotationGroup.Html -> copy(entries = entries.mapIndexedNotNull { i, e ->
        if (i == index) note?.let { e.withNote(note = it.ifEmpty { null }) } else e
    }.mapIndexed { i, e -> e.withNote(number = i + 1) })
}

@Composable
internal fun AnnotationRows(group: AttachmentAnnotationGroup, editor: RequestEditor, jump: (Int) -> Unit) {
    var editing by remember(group) { mutableIntStateOf(-1) }
    repeat(group.count) { i ->
        val (quote, note) = when (group) {
            is AttachmentAnnotationGroup.Text -> group.entries[i].let { it.quote to it.note }
            is AttachmentAnnotationGroup.Image -> "Mark #${i + 1}" to group.marks[i].note
            is AttachmentAnnotationGroup.Html -> group.entries[i].let { it.summary() to it.note }
        }
        AnnotationRow(quote, note.orEmpty(), { editing = i }, { jump(i) })
        if (editing == i) {
            val required = group is AttachmentAnnotationGroup.Text ||
                (group is AttachmentAnnotationGroup.Html && group.entries[i] is HtmlAnnotationEntry.Text)
            NoteDialog(group.target.label, quote, note.orEmpty(), required, { editing = -1 },
                delete = { editor.update(group.change(i, null)) }) { editor.update(group.change(i, it)); editing = -1 }
        }
    }
}

@Composable
private fun AnnotationRow(quote: String, note: String, edit: () -> Unit, jump: () -> Unit) {
    TonalCard {
        Row(Modifier.fillMaxWidth().padding(start = 16.dp, top = 10.dp, bottom = 10.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(quote, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3, overflow = TextOverflow.Ellipsis)
                if (note.isNotEmpty()) Text(note, style = MaterialTheme.typography.bodyMedium)
            }
            IconButton(onClick = jump) { Icon(Icons.Rounded.MyLocation, "Jump to source") }
            IconButton(onClick = edit) { Icon(Icons.Rounded.Edit, "Edit annotation") }
        }
    }
}

@Composable
internal fun AnnotationsSheet(
    editor: RequestEditor, browser: AttachmentBrowser, search: PageSearch, dismiss: () -> Unit,
) {
    var editing by remember { mutableStateOf<MarkdownSelection?>(null) }
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surface) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Annotations · ${editor.draft.annotationCount}", style = MaterialTheme.typography.titleLarge)
            if (editor.draft.annotationCount == 0) {
                TonalCard {
                    Text("Select a passage in the message and choose Add Annotation, or open an attachment to mark it up.",
                        Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            editor.draft.annotations.forEach { note ->
                AnnotationRow(note.quote, note.note, { editing = note.anchor() }) {
                    dismiss()
                    search.visible = true
                    search.search(note.quote, true)
                }
            }
            editor.draft.attachmentAnnotations.forEach { group ->
                Text(group.target.label, Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleMedium)
                AnnotationRows(group, editor) { index ->
                    dismiss()
                    browser.jump(group, index)
                }
            }
        }
        editing?.let { PassageEditor(editor, it) { editing = null } }
    }
}
