package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

internal class EarlierExchanges(
    private val backend: RemoteBackend, private val key: AgentKey, private val scope: CoroutineScope,
) {
    var expanded by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    private var requestedPage by mutableIntStateOf(-1)
    fun loading(pages: List<SessionHistory>) = requestedPage == pages.size

    fun load(pages: List<SessionHistory>, online: Boolean) {
        expanded = true
        if (!online) {
            error = "Can't reach the Mac."
            requestedPage = -1
            return
        }
        if (loading(pages) || pages.lastOrNull()?.more == false) return
        error = null
        requestedPage = pages.size
        val cursor = pages.lastOrNull()?.items?.minByOrNull { it.at }?.id
        scope.launch {
            try {
                backend.fetchSessionHistory(key.macId, key.agentKey, beforeId = cursor)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                error = e.message ?: "Could not load session history."
                requestedPage = -1
            }
        }
    }

    fun retry(pages: List<SessionHistory>, online: Boolean) {
        requestedPage = -1
        load(pages, online)
    }
}

@Composable
internal fun SessionHistorySection(
    earlier: EarlierExchanges, pages: List<SessionHistory>, browser: AttachmentBrowser, mac: MacRuntimeState,
) {
    if (!earlier.expanded) {
        FilledTonalButton(onClick = { if (pages.isEmpty()) earlier.load(pages, mac.online) else earlier.expanded = true },
            modifier = Modifier.fillMaxWidth(), shape = CircleShape) {
            Icon(Icons.Rounded.History, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text("Earlier exchanges")
        }
        return
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text("Session history", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
        TextButton(onClick = { earlier.expanded = false }) { Text("Collapse") }
    }
    if (!mac.online || earlier.error != null || earlier.loading(pages)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(if (!mac.online) "Can't reach the Mac." else earlier.error ?: "Loading history…", Modifier.weight(1f))
            TextButton({ earlier.retry(pages, mac.online) }) { Text("Retry") }
        }
    } else if (pages.lastOrNull()?.more == true) {
        FilledTonalButton(onClick = { earlier.load(pages, mac.online) }, modifier = Modifier.fillMaxWidth()) {
            Text("Load older")
        }
    } else if (pages.firstOrNull()?.items?.isEmpty() == true) {
        Text("No earlier exchanges.", style = MaterialTheme.typography.bodySmall)
    }
    val exchanges = remember(pages) { pages.flatMap { it.items }.distinctBy { it.id }.sortedBy { it.at } }
    exchanges.forEach { item ->
        key(item.id) { ExchangeCard(item, browser, mac) }
    }
    SoftDivider()
}

@Composable
private fun ExchangeCard(item: SessionExchange, browser: AttachmentBrowser, mac: MacRuntimeState) {
    var expanded by remember { mutableStateOf(false) }
    TonalCard(onClick = { expanded = !expanded }) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(when {
                    item.awayReport -> "Away report"
                    item.isNote -> "Note"
                    else -> item.channel
                }, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                RelativeTimeText(item.at)
                Icon(if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore, "Toggle exchange")
            }
            if (!expanded) Text(PreviewLine.make(item.message), maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            else {
                SoftDivider()
                if (item.markdown) RequestMarkdown(item.message, browser, mac, item.inlineAssets, item.refs, readOnly = true)
                else FindText(item.message)
                AssetList(item.pictures, browser, true, item.attachmentAnnotations)
                item.qs.forEach { q ->
                    FindText(q.text, style = MaterialTheme.typography.titleSmall)
                    q.selected.forEach { FindText(it, color = MaterialTheme.colorScheme.primary) }
                    q.input?.let { FindText(it) }
                    AssetList(q.pictures, browser, true, item.attachmentAnnotations)
                    if (q.files > 0uL) Text("${q.files} files")
                }
                item.noteReply?.let { FindText("${it.delivery} · ${it.text}") }
                if (item.notes > 0uL) Text("${item.notes} passage annotations")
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
