@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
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
                minLines = 2, maxLines = 7, label = stringResource(if (required) R.string.note_title else R.string.annotation_note_optional))
            if (delete != null) TextButton(onClick = delete) { Text(stringResource(R.string.action_delete), color = MaterialTheme.colorScheme.error) }
        }
    }, confirmButton = {
        TextButton(onClick = { save(text.trim()) }, enabled = !required || text.isNotBlank()) { Text(stringResource(R.string.action_save)) }
    }, dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.action_cancel)) } })
}

@Composable
internal fun PassageEditor(editor: RequestEditor, anchor: MarkdownSelection, dismiss: () -> Unit) {
    val notes = editor.draft.annotations
    val current = notes.find { it.id == anchor.overlapId }
    fun update(items: List<DraftAnnotation>) {
        editor.save(editor.draft.copy(annotations = items.sortedBy { it.start }))
        dismiss()
    }
    NoteDialog(stringResource(if (current == null) R.string.action_add_annotation else R.string.annotation_edit), anchor.quote, current?.note.orEmpty(), true, dismiss,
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

internal val AttachmentAnnotationTarget.label: String
    @Composable get() = when (this) {
        is AttachmentAnnotationTarget.Attachment -> name ?: path ?: stringResource(R.string.history_attachment)
        is AttachmentAnnotationTarget.LinkedFile -> name ?: path
        is AttachmentAnnotationTarget.ReplyImage -> filename ?: stringResource(R.string.history_reply_image)
        is AttachmentAnnotationTarget.InlineHtml -> label ?: stringResource(R.string.history_html_block, blockIndex + 1)
    }

internal fun HtmlAnnotationEntry.withNote(number: Int = this.number, note: String? = this.note) = when (this) {
    is HtmlAnnotationEntry.Area -> copy(number = number, note = note)
    is HtmlAnnotationEntry.Element -> copy(number = number, note = note)
    is HtmlAnnotationEntry.Text -> copy(number = number, note = note)
}

@Composable
internal fun HtmlAnnotationEntry.summary() = when (this) {
    is HtmlAnnotationEntry.Area -> container ?: stringResource(R.string.history_area)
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
internal fun AttachmentAnnotationGroup.annotationText(index: Int) = when (this) {
    is AttachmentAnnotationGroup.Text -> entries[index].let { it.quote to it.note }
    is AttachmentAnnotationGroup.Image -> stringResource(R.string.annotation_mark_number, index + 1) to marks[index].note
    is AttachmentAnnotationGroup.Html -> entries[index].let { it.summary() to it.note }
}

@Composable
internal fun AnnotationRows(group: AttachmentAnnotationGroup, editor: RequestEditor, jump: (Int) -> Unit) {
    var editing by remember(group) { mutableIntStateOf(-1) }
    repeat(group.count) { i ->
        val (quote, note) = group.annotationText(i)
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
            IconButton(onClick = jump) { Icon(Icons.Rounded.MyLocation, stringResource(R.string.annotation_jump)) }
            IconButton(onClick = edit) { Icon(Icons.Rounded.Edit, stringResource(R.string.annotation_edit)) }
        }
    }
}

@Composable
internal fun AnnotationsSheet(
    editor: RequestEditor, browser: AttachmentBrowser, search: PageSearch, dismiss: () -> Unit,
) {
    var editing by remember { mutableStateOf<MarkdownSelection?>(null) }
    ModalBottomSheet(
        onDismissRequest = dismiss,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding()
            .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.annotations_title_count, editor.draft.annotationCount), style = MaterialTheme.typography.titleLarge)
            if (editor.draft.annotationCount == 0) {
                TonalCard {
                    Text(stringResource(R.string.annotations_empty_hint),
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
