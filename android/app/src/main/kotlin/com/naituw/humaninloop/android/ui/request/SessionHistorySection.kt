package com.naituw.humaninloop.android.ui.request

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.ui.theme.LocalMessageSurfaceColor
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

internal class EarlierExchanges(
    private val editor: RequestEditor, private val key: AgentKey, private val scope: CoroutineScope,
) {
    var expanded by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    private var requestedPage by mutableIntStateOf(-1)
    fun loading(pages: List<SessionHistory>) = requestedPage == pages.size

    fun load(pages: List<SessionHistory>, online: Boolean) {
        expanded = true
        if (!online) {
            error = editor.context.getString(R.string.mac_offline_banner)
            requestedPage = -1
            return
        }
        if (loading(pages) || pages.lastOrNull()?.more == false) return
        error = null
        requestedPage = pages.size
        val cursor = pages.lastOrNull()?.items?.minByOrNull { it.at }?.id
        scope.launch {
            try {
                editor.backend.fetchSessionHistory(key.macId, key.agentKey, beforeId = cursor)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                error = e.message ?: editor.context.getString(R.string.error_action_failed)
                requestedPage = -1
            }
        }
    }

    fun retry(pages: List<SessionHistory>, online: Boolean) {
        requestedPage = -1
        load(pages, online)
    }

    fun onOffline() {
        requestedPage = -1
    }
}

@Composable
internal fun SessionHistorySection(
    earlier: EarlierExchanges, pages: List<SessionHistory>, browser: AttachmentBrowser, mac: MacRuntimeState,
    modifier: Modifier = Modifier,
) {
    if (!earlier.expanded) return
    val visible = remember { MutableTransitionState(false).apply { targetState = true } }
    AnimatedVisibility(
        visibleState = visible,
        modifier = modifier,
        enter = expandVertically(expandFrom = Alignment.Top) + fadeIn(),
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.request_session_history), Modifier.weight(1f).padding(start = 4.dp),
                    style = MaterialTheme.typography.titleSmall)
                TextButton(onClick = { earlier.expanded = false }) { Text(stringResource(R.string.action_collapse)) }
            }
            val secondary = MaterialTheme.colorScheme.onSurfaceVariant
            when {
                !mac.online || earlier.error != null -> Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(earlier.error ?: stringResource(R.string.mac_offline_banner), Modifier.weight(1f),
                        style = MaterialTheme.typography.bodySmall, color = secondary)
                    TextButton({ earlier.retry(pages, mac.online) }, enabled = mac.online) {
                        Text(stringResource(R.string.action_retry))
                    }
                }
                earlier.loading(pages) -> Row(verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    Text(stringResource(R.string.request_loading_history), style = MaterialTheme.typography.bodySmall, color = secondary)
                }
                pages.lastOrNull()?.more == true -> TextButton({ earlier.load(pages, mac.online) }) {
                    Text(stringResource(R.string.request_load_older))
                }
                else -> Text(stringResource(R.string.request_no_earlier_records),
                    style = MaterialTheme.typography.bodySmall, color = secondary)
            }
            val exchanges = remember(pages) { pages.flatMap { it.items }.distinctBy { it.id }.sortedBy { it.at } }
            exchanges.forEach { item ->
                key(item.id) { ExchangeCard(item, browser, mac) }
            }
            Row(Modifier.fillMaxWidth().padding(top = 6.dp).semantics { heading() },
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SoftDivider(Modifier.weight(1f))
                Text(stringResource(R.string.request_current_divider), style = MaterialTheme.typography.labelMedium, color = secondary)
                SoftDivider(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun ExchangeCard(item: SessionExchange, browser: AttachmentBrowser, mac: MacRuntimeState) {
    var expanded by remember { mutableStateOf(false) }
    val notePalette = if (item.isNote) AskHumanColors.notePalette(item.awayReport) else null
    val base = MaterialTheme.colorScheme.surfaceContainerLowest
    val cardBg = notePalette?.cardBackground(base) ?: base
    TonalCard(
        containerColor = cardBg,
        border = notePalette?.let { BorderStroke(1.dp, it.cardBorder()) },
        onClick = { expanded = !expanded },
    ) {
        CompositionLocalProvider(LocalMessageSurfaceColor provides cardBg) {
            Column(Modifier.fillMaxWidth().animateContentSize().padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (item.isNote) {
                        NoteBadge(item.awayReport, compact = true)
                        Spacer(Modifier.weight(1f))
                    } else {
                        Text(item.channel, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                    }
                    RelativeTimeText(item.at)
                    Icon(if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore, stringResource(if (expanded) R.string.action_collapse else R.string.action_expand))
                }
                if (!expanded) {
                    Text(PreviewLine.make(item.message), maxLines = 2, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (item.isNote) SessionNoteOutcome(item.noteReply, expanded = false)
                } else {
                    SoftDivider()
                    if (item.markdown) RequestMarkdown(item.message, browser, mac, item.inlineAssets, item.refs, readOnly = true)
                    else FindText(item.message)
                    AssetList(item.pictures, browser, true, item.attachmentAnnotations)
                    if (!item.isNote) {
                        item.qs.forEach { q ->
                            if (item.markdown) {
                                InlineMarkdownText(
                                    source = q.text,
                                    browser = browser,
                                    mac = mac,
                                    inlineAssets = item.inlineAssets,
                                    refs = item.refs,
                                    readOnly = true,
                                    style = MaterialTheme.typography.titleSmall,
                                )
                            } else {
                                FindText(q.text, style = MaterialTheme.typography.titleSmall)
                            }
                            q.selected.forEach { FindText(it, color = MaterialTheme.colorScheme.primary) }
                            q.input?.let { FindText(it) }
                            AssetList(q.pictures, browser, true, item.attachmentAnnotations)
                            if (q.files > 0uL) Text(stringResource(R.string.content_file_count, q.files.toLong()))
                        }
                    } else {
                        SessionNoteOutcome(item.noteReply, expanded = true)
                    }
                    if (item.notes > 0uL) Text(stringResource(R.string.request_annotations_count, item.notes.toLong()))
                    item.attachmentAnnotations.forEach { group ->
                        FindText(group.name, style = MaterialTheme.typography.titleSmall)
                        group.entries.forEach { e -> FindText("${e.quote}\n${e.note}") }
                        group.marks.forEach { mark -> FindText("#${mark.number} ${mark.note.orEmpty()}") }
                        group.htmlEntries.forEach { e -> FindText("#${e.number} ${e.summary()} ${e.note.orEmpty()}") }
                    }
                }
            }
        }
    }
}

@Composable
private fun SessionNoteOutcome(reply: SessionNoteReply?, expanded: Boolean) {
    if (reply == null) {
        NoteReceivedChip()
        return
    }
    val receivePalette = AskHumanColors.notePalette(awayReport = false)
    val base = LocalMessageSurfaceColor.current ?: MaterialTheme.colorScheme.surfaceContainerLowest
    val delivery = when (reply.delivery) {
        "wake" -> stringResource(R.string.note_wake_reply)
        "interject" -> stringResource(R.string.agent_detail_interject)
        else -> reply.delivery.takeIf { it.isNotBlank() }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                stringResource(R.string.note_reply),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (delivery != null) {
                Surface(
                    shape = CircleShape,
                    color = receivePalette.badgeSurface(base),
                    contentColor = receivePalette.ink,
                    border = BorderStroke(0.75.dp, receivePalette.badgeBorder()),
                ) {
                    Text(
                        delivery,
                        Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
            }
        }
        val text = reply.text.trim()
        if (text.isNotEmpty()) {
            if (expanded) FindText(text)
            else Text(text, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
        }
        val counts = buildList {
            if (reply.attachments > 0uL) add(stringResource(R.string.content_file_count, reply.attachments.toLong()))
            if (reply.notes > 0uL) add(stringResource(R.string.request_annotations_count, reply.notes.toLong()))
        }
        if (counts.isNotEmpty()) {
            Text(
                counts.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
