package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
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
    enabled: Boolean, onSwitch: (RequestKey) -> Unit, onAnnotations: () -> Unit,
) {
    val editor = browser.editor
    val key = editor.key
    val current = state.request(key.macId, key.requestId) ?: return
    val group = current.noteGroup()
    val others = if (group == null) emptyList() else state.visibleRequests().filter {
        it.key != key && it.noteGroup() == group
    }
    val wake = ask.replyMode == "wake"
    val reply = ask.replyMode == "interject" || wake
    val draft = editor.draft
    val answered = draft.answer(0).let { it.text.isNotBlank() || it.attachments.isNotEmpty() } || draft.annotationCount > 0
    val ready = enabled && mac.online && editor.ready(state)
    var consent by remember { mutableStateOf(false) }
    if (reply || answered) {
        val answer = draft.answer(0)
        TonalCard {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ReplyInput(answer.text, "Reply to this note", enabled, {
                    if (it.codePointCount(0, it.length) <= MAX_ANSWER_TEXT_CHARS) editor.answer(0, answer.copy(text = it))
                })
                ReplyAttachments(0, browser, state, enabled)
                Text(when {
                    wake -> "Replying starts a new turn in this session."
                    reply -> "Your message will join the agent’s current turn."
                    else -> "Replies are unavailable. Your draft is saved."
                }, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        verticalAlignment = Alignment.CenterVertically) {
        if (browser.canAnnotate) {
            FilledTonalButton(onClick = onAnnotations, modifier = Modifier.weight(1f, fill = false), shape = CircleShape,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp)) {
                Text("Annotations (${draft.annotationCount})")
            }
        }
        if (answered) {
            Button(onClick = { consent = true }, enabled = reply && ready) { Text(if (wake) "Wake & reply" else "Reply") }
        } else {
            Button(onClick = { editor.submit { receiveNotes(key.macId, listOf(current)) } }, enabled = ready) {
                Text("Received")
            }
        }
    }
    if (others.isNotEmpty()) {
        SoftDivider()
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Other notes · ${others.size}", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
            FilledTonalButton(onClick = { editor.submit { receiveNotes(key.macId, others + current) } }, shape = CircleShape,
                enabled = ready && !answered && others.none { it.hasDraft || state.submissionFor(it.key) != null }) {
                Text("All received")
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
    if (consent && reply) AlertDialog(onDismissRequest = { consent = false },
        title = { Text(if (wake) "Wake this agent?" else "Send to the running agent?") },
        text = { Text(if (wake) "This reply resumes the session and may use additional tokens."
            else "Your reply will be delivered as an interjection in this session.") },
        confirmButton = {
            TextButton({ consent = false; editor.send(ask, wake = wake) }, enabled = ready) { Text("Send reply") }
        }, dismissButton = { TextButton({ consent = false }) { Text("Back") } })
}
