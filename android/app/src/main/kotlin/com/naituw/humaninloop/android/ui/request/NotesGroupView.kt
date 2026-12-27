package com.naituw.humaninloop.android.ui.request

import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.inbox.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*

@Composable
internal fun NotesGroupView(
    browser: AttachmentBrowser, ask: AskView, state: EngineState, mac: MacRuntimeState,
    enabled: Boolean, canReply: Boolean, needsWake: Boolean,
    onSwitch: (RequestKey) -> Unit, onAnnotations: () -> Unit,
) {
    val editor = browser.editor
    val key = editor.key
    val current = state.request(key.macId, key.requestId) ?: return
    val group = current.noteGroup()
    val others = if (group == null) emptyList() else state.visibleRequests().filter {
        it.key != key && it.noteGroup() == group
    }
    val wake = needsWake || ask.replyMode == "wake"
    val draft = editor.draft
    val answer = draft.answer(0)
    val answered = if (canReply) answer.text.isNotBlank() || answer.attachments.isNotEmpty() || draft.annotationCount > 0
        else !draft.isEmpty
    val ready = enabled && mac.online && editor.ready(state)
    var consent by remember(canReply, wake) { mutableStateOf(false) }
    val replyAction = stringResource(if (wake) R.string.note_wake_reply else R.string.note_reply)
    val hint = stringResource(if (wake) R.string.note_reply_wake_hint else R.string.note_reply_join_turn)
    if (canReply) {
        TonalCard {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ReplyInput(answer.text, stringResource(R.string.note_reply_placeholder), enabled, {
                    if (it.codePointCount(0, it.length) <= MAX_ANSWER_TEXT_CHARS) editor.answer(0, answer.copy(text = it))
                })
                ReplyAttachments(0, browser, state, enabled)
                Text(if (needsWake) stringResource(R.string.note_reply_needs_wake) else hint,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (needsWake) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    } else if (answered) {
        UnavailableDraft(editor, enabled && editor.preparing == 0)
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        verticalAlignment = Alignment.CenterVertically) {
        if (browser.canAnnotate) {
            FilledTonalButton(onClick = onAnnotations, modifier = Modifier.weight(1f, fill = false), shape = CircleShape,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp)) {
                Text(stringResource(R.string.request_annotations_count, draft.annotationCount))
            }
        }
        if (answered && canReply) {
            Button(onClick = { consent = true }, enabled = ready) { Text(replyAction) }
        } else if (!answered) {
            Button(onClick = { editor.submit { receiveNotes(key.macId, listOf(current)) } }, enabled = ready) {
                Text(stringResource(R.string.action_received))
            }
        }
    }
    if (others.isNotEmpty()) {
        SoftDivider()
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.note_other_count, others.size), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
            FilledTonalButton(onClick = { editor.submit { receiveNotes(key.macId, others + current) } }, shape = CircleShape,
                enabled = ready && !answered && others.all(state::canReceiveNote)) {
                Text(stringResource(R.string.action_all_received))
            }
        }
        others.forEach { row ->
            TonalCard(onClick = { onSwitch(row.key) }) {
                Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    FindText(PreviewLine.make(row.summary.preview), Modifier.weight(1f))
                    RelativeTimeText(row.summary.createdAt)
                }
            }
        }
    }
    if (consent && answered && canReply) AlertDialog(onDismissRequest = { consent = false },
        title = { Text(replyAction) },
        text = { Text(if (wake) stringResource(R.string.note_reply_wake_consent) else hint) },
        confirmButton = {
            TextButton({ consent = false; editor.send(ask, wake = wake) }, enabled = ready) {
                Text(stringResource(R.string.action_send))
            }
        }, dismissButton = { TextButton({ consent = false }) { Text(stringResource(R.string.action_back)) } })
}

@Composable
private fun UnavailableDraft(editor: RequestEditor, enabled: Boolean) {
    val context = LocalContext.current
    val draft = editor.draft
    val preview = buildList {
        val answer = draft.answer(0)
        if (answer.text.isNotEmpty()) add(answer.text)
        answer.attachments.forEach { add(it.name) }
        draft.annotations.forEach { add("${it.quote}\n${it.note}") }
        draft.attachmentAnnotations.forEach { group ->
            add(group.target.label)
            repeat(group.count) { index ->
                val (quote, note) = group.annotationText(index)
                add(listOfNotNull(quote, note).joinToString("\n"))
            }
        }
    }.joinToString("\n\n")
    TonalCard {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.note_reply_unavailable), style = MaterialTheme.typography.titleSmall)
            SelectionContainer { FindText(preview) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = {
                    val clip = ClipData.newPlainText(context.getString(R.string.inbox_draft), preview)
                    try {
                        context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
                    } catch (_: RuntimeException) {
                        Toast.makeText(context, R.string.clipboard_too_large, Toast.LENGTH_LONG).show()
                    }
                }) { Text(stringResource(R.string.action_copy)) }
                TextButton(onClick = editor::clearDraft, enabled = enabled) {
                    Text(stringResource(R.string.note_reply_clear_draft), color = MaterialTheme.colorScheme.error)
                }
            }
        }
    }
}
