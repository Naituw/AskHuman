package com.naituw.humaninloop.android.ui.request

import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.MailOutline
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.CalmSectionTitle
import com.naituw.humaninloop.android.ui.common.GroupedListCard
import com.naituw.humaninloop.android.ui.common.GroupedListDivider
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.inbox.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.ui.theme.LocalMessageSurfaceColor
import com.naituw.humaninloop.android.ui.theme.NotePalette
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*

@Composable
internal fun NoteBadge(awayReport: Boolean, compact: Boolean = false) {
    val palette = AskHumanColors.notePalette(awayReport)
    val base = LocalMessageSurfaceColor.current ?: MaterialTheme.colorScheme.surfaceContainerLowest
    Surface(
        shape = CircleShape,
        color = palette.badgeSurface(base),
        contentColor = palette.ink,
        border = BorderStroke(0.75.dp, palette.badgeBorder()),
    ) {
        Row(
            Modifier.padding(
                horizontal = if (compact) 7.dp else 9.dp,
                vertical = if (compact) 2.dp else 4.dp,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 5.dp),
        ) {
            Icon(
                if (awayReport) Icons.Rounded.Bedtime else Icons.Rounded.MailOutline,
                null,
                Modifier.size(if (compact) 12.dp else 15.dp),
            )
            Text(
                stringResource(if (awayReport) R.string.inbox_kind_away_report else R.string.note_title),
                style = if (compact) MaterialTheme.typography.labelSmall else MaterialTheme.typography.labelMedium,
            )
        }
    }
}

@Composable
internal fun NoteReceivedChip() {
    val palette = AskHumanColors.notePalette(awayReport = false)
    val base = LocalMessageSurfaceColor.current ?: MaterialTheme.colorScheme.surfaceContainerLowest
    Surface(
        shape = CircleShape,
        color = palette.badgeSurface(base),
        contentColor = palette.ink,
        border = BorderStroke(0.75.dp, palette.badgeBorder()),
    ) {
        Row(
            Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(Icons.Rounded.Check, null, Modifier.size(14.dp))
            Text(stringResource(R.string.action_received), style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
internal fun NotesGroupView(
    browser: AttachmentBrowser, ask: AskView, state: EngineState, enabled: Boolean,
    canReply: Boolean, needsWake: Boolean, others: List<InboxItem>, onSwitch: (RequestKey) -> Unit,
) {
    val editor = browser.editor
    val answer = editor.draft.answer(0)
    if (canReply) {
        val hint = when {
            needsWake -> R.string.note_reply_needs_wake
            ask.replyMode == "wake" -> R.string.note_reply_wake_hint
            else -> R.string.note_reply_join_turn
        }
        TonalCard {
            Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ReplyInput(answer.text, stringResource(R.string.note_reply_placeholder), enabled, {
                    if (it.codePointCount(0, it.length) <= MAX_ANSWER_TEXT_CHARS) editor.answer(0, answer.copy(text = it))
                })
                ReplyAttachments(0, browser, state, enabled)
                Text(stringResource(hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (needsWake) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    } else if (!editor.draft.isEmpty) {
        UnavailableDraft(editor, enabled && editor.preparing == 0)
    }
    if (others.isNotEmpty()) {
        CalmSectionTitle(stringResource(R.string.note_other_count, others.size))
        GroupedListCard {
            others.forEachIndexed { index, row ->
                if (index > 0) GroupedListDivider()
                val away = row.view?.ask?.awayReport == true
                val palette = AskHumanColors.notePalette(away)
                Row(
                    Modifier.fillMaxWidth().clickable { onSwitch(row.key) }.padding(14.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Icon(
                        if (away) Icons.Rounded.Bedtime else Icons.Rounded.MailOutline,
                        null,
                        Modifier.padding(top = 2.dp).size(16.dp),
                        tint = palette.ink,
                    )
                    FindText(PreviewLine.make(row.summary.preview), Modifier.weight(1f))
                    RelativeTimeText(row.summary.createdAt)
                }
            }
        }
    }
}

@Composable
internal fun NoteActionBar(
    browser: AttachmentBrowser, ask: AskView, state: EngineState, mac: MacRuntimeState, enabled: Boolean,
    canReply: Boolean, needsWake: Boolean, current: InboxItem, others: List<InboxItem>, onAnnotations: () -> Unit,
) {
    val editor = browser.editor
    val draft = editor.draft
    val answer = draft.answer(0)
    val answered = answer.text.isNotBlank() || answer.attachments.isNotEmpty() || draft.annotationCount > 0
    val ready = enabled && mac.online && editor.ready(state)
    val wake = needsWake || ask.replyMode == "wake"
    val replyAction = stringResource(if (wake) R.string.note_wake_reply else R.string.note_reply)
    var consent by remember(canReply, wake) { mutableStateOf(false) }
    val receivePalette = AskHumanColors.notePalette(awayReport = false)
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow, contentColor = MaterialTheme.colorScheme.onSurface) {
        Column(Modifier.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))) {
            SoftDivider()
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                AnnotationButton(browser, onAnnotations)
                if (answered) {
                    Button(onClick = { consent = true }, enabled = ready, shape = CircleShape,
                        modifier = Modifier.weight(1f).heightIn(min = 44.dp)) {
                        Text(replyAction)
                    }
                } else {
                    NoteReceivedButton(
                        text = stringResource(R.string.action_received),
                        palette = receivePalette,
                        enabled = ready,
                        modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                        onClick = { editor.submit { receiveNotes(current.macId, listOf(current)) } },
                    )
                    if (others.isNotEmpty()) {
                        NoteReceivedButton(
                            text = stringResource(R.string.action_all_received),
                            palette = receivePalette,
                            enabled = ready && others.all(state::canReceiveNote),
                            modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                            onClick = { editor.submit { receiveNotes(current.macId, others + current) } },
                        )
                    }
                }
            }
        }
    }
    if (consent && answered && canReply) AlertDialog(onDismissRequest = { consent = false },
        title = { Text(replyAction) },
        text = { Text(stringResource(if (wake) R.string.note_reply_wake_consent else R.string.note_reply_join_turn)) },
        confirmButton = {
            TextButton({ consent = false; editor.send(ask, wake = wake) }, enabled = ready) {
                Text(stringResource(R.string.action_send))
            }
        }, dismissButton = { TextButton({ consent = false }) { Text(stringResource(R.string.action_back)) } })
}

@Composable
private fun NoteReceivedButton(
    text: String,
    palette: NotePalette,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val base = MaterialTheme.colorScheme.surfaceContainerLowest
    val container = palette.buttonBackground(base)
    val border = palette.buttonBorder()
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        modifier = modifier,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
        colors = ButtonDefaults.outlinedButtonColors(
            containerColor = container,
            contentColor = palette.ink,
            disabledContainerColor = container.copy(alpha = 0.55f),
            disabledContentColor = palette.ink.copy(alpha = 0.55f),
        ),
        border = BorderStroke(1.dp, if (enabled) border else border.copy(alpha = palette.buttonBorderAlpha * 0.45f)),
    ) {
        Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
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
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
