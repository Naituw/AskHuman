@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.naituw.humaninloop.android.ui.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.OutboxItem

internal val InboxItem.isNote get() = view?.ask?.isNote == true

internal fun InboxItem.noteGroup() = if (!isNote) null else view?.agentKey?.let {
    Triple(macId, summary.project.key, it)
}

internal fun EngineState.visibleRequests() = inbox.filterNot { it.locallyDismissedWhileOffline }
    .sortedByDescending { it.summary.createdAt }

internal fun EngineState.submissionFor(key: RequestKey): OutboxItem? = outbox.firstOrNull { item ->
    item.macId == key.macId && when (val message = item.message()) {
        is AnswerSubmit -> message.requestId == key.requestId
        is ConfirmDecide -> message.requestId == key.requestId
        is NoteAckBatch -> key.requestId in message.requestIds
        else -> false
    }
}

internal suspend fun RemoteBackend.receiveNotes(macId: String, items: List<InboxItem>) {
    items.map { it.requestId }.chunked(MAX_NOTE_ACK_BATCH).forEach { ackNotesBatch(macId, it) }
}

@Composable
fun InboxScreen(
    controller: AppController,
    state: EngineState,
    selectedRequest: RequestKey? = null,
    onOpenRequest: (RequestKey) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenAgent: (AgentKey) -> Unit,
    onEditSessionMark: (macId: String, agentKey: String, currentTitle: String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (state.macs.isEmpty()) {
        Column(modifier.fillMaxSize().padding(24.dp), verticalArrangement = Arrangement.Center,
            horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(Icons.Rounded.Devices, null, Modifier.size(56.dp), tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.height(16.dp))
            Text("Connect your first Mac", style = MaterialTheme.typography.titleLarge)
            Text("Answer agent requests from your phone.", Modifier.padding(vertical = 10.dp),
                style = MaterialTheme.typography.bodyMedium)
            Button(onClick = onOpenPairing) { Text("Add Mac") }
            TextButton(onClick = { controller.setDemoMode(true) }) { Text("Preview with sample data") }
        }
        return
    }
    var type by rememberSaveable { mutableIntStateOf(0) }
    var selectedMac by rememberSaveable { mutableStateOf<String?>(null) }
    val macId = selectedMac?.takeIf { it in state.macs }
    val groups = remember(state.inbox, type, macId) {
        state.visibleRequests().filter {
            (macId == null || it.macId == macId) && when (type) {
                1 -> it.summary.kind == "ask" && !it.isNote
                2 -> it.summary.kind == "confirm"
                else -> true
            }
        }.groupBy { it.macId to it.summary.project.key }
    }
    val context = LocalContext.current
    Column(modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text("Inbox", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            ConnectionStatusChip(state.connection)
        }
        TrafficReminderBanner(state.trafficReminder)
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            listOf("All", "Questions", "Confirmations").forEachIndexed { index, title ->
                FilterChip(selected = type == index, onClick = { type = index }, label = { Text(title) })
            }
            if (state.macs.size > 1) {
                VerticalDivider(Modifier.height(22.dp))
                state.macs.values.forEach { mac ->
                    FilterChip(selected = macId == mac.macId,
                        onClick = { selectedMac = mac.macId.takeUnless { it == macId } },
                        leadingIcon = { Icon(deviceIconVector(mac.icon), null, Modifier.size(16.dp)) },
                        label = { Text(mac.displayName) })
                }
            }
        }
        if (groups.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(if (type == 0 && macId == null) "All caught up" else "No matching requests",
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        LazyColumn(contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            groups.forEach { (group, requests) ->
                val mac = state.macs[group.first] ?: return@forEach
                item {
                    Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Icon(deviceIconVector(mac.icon), null, Modifier.size(18.dp))
                        Text("${mac.displayName}  ·  ${requests.first().summary.project.name}", Modifier.weight(1f),
                            maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall)
                        if (!mac.online) Text("Offline", style = MaterialTheme.typography.labelMedium)
                    }
                }
                requests.groupBy { it.noteGroup() ?: it.key }.values.forEach { rows ->
                    val first = rows.first()
                    item(key = "${first.macId}/${first.requestId}") {
                        val ready = mac.online && rows.none { it.hasDraft || state.submissionFor(it.key) != null }
                        InboxCard(rows, mac, selectedRequest, ready, onOpenRequest, onOpenAgent, onEditSessionMark,
                            onReceive = {
                                controller.scope.launchUi(context) { controller.backend.receiveNotes(mac.macId, rows) }
                            },
                            onRemove = { item ->
                                controller.scope.launchUi(context) {
                                    controller.backend.dismissOfflineRequest(mac.macId, item.requestId)
                                }
                            })
                    }
                }
            }
        }
    }
}

@Composable
private fun InboxCard(
    rows: List<InboxItem>, mac: MacRuntimeState, selected: RequestKey?, canReceive: Boolean,
    open: (RequestKey) -> Unit, openAgent: (AgentKey) -> Unit,
    edit: (String, String, String?) -> Unit, onReceive: () -> Unit, onRemove: (InboxItem) -> Unit,
) {
    val first = rows.first()
    val agent = first.view?.agentKey
    val title = first.view?.sessionTitle ?: first.summary.sessionTitle
    val mark = mac.marks[agent]
    var menu by remember { mutableStateOf<InboxItem?>(null) }
    var removing by remember { mutableStateOf<InboxItem?>(null) }
    val selectedCard = rows.any { it.key == selected }
    val secondaryColor = if (selectedCard) {
        MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.78f)
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    Surface(Modifier.fillMaxWidth(), shape = MaterialTheme.shapes.medium,
        color = if (selectedCard) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface) {
        Column(Modifier.combinedClickable(onClick = { open(first.key) }, onLongClick = { menu = first })
            .padding(horizontal = 12.dp, vertical = 10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SessionAvatarWithMark(first.summary.agent.kind, mark, showLabel = false)
                Column(Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(title ?: first.summary.agent.label, Modifier.weight(1f, fill = false),
                            maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
                        SessionMarkLabel(mark)
                    }
                    val kind = when {
                        first.isNote && rows.all { it.view?.ask?.awayReport == true } -> "Away report"
                        first.isNote -> "Notes"
                        first.summary.kind == "confirm" -> "Confirmation"
                        first.summary.escalated -> "Escalated question"
                        else -> "Question"
                    }
                    Text("${first.summary.agent.label} · $kind" + if (rows.size > 1) " (${rows.size})" else "",
                        style = MaterialTheme.typography.labelMedium, color = secondaryColor)
                }
                RelativeTimeText(first.summary.createdAt, color = secondaryColor)
                if (agent != null || !mac.online) {
                    IconButton(onClick = { menu = first }, modifier = Modifier.size(30.dp)) {
                        Icon(Icons.Rounded.MoreVert, "Request actions")
                    }
                }
            }
            rows.forEach { item ->
                val summary = item.summary
                val preview = remember(summary) { PreviewLine.make(summary.preview) }
                Row(Modifier.fillMaxWidth().then(if (rows.size == 1) Modifier else Modifier.combinedClickable(
                    onClick = { open(item.key) }, onLongClick = { menu = item },
                )).padding(top = 8.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    if (item.unread) Box(Modifier.size(8.dp).semantics { contentDescription = "Unread" }
                        .background(MaterialTheme.colorScheme.primary, CircleShape))
                    if (item.hasDraft) Icon(Icons.Rounded.Edit, "Draft", Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.primary)
                    if (rows.size > 1 && item.view?.ask?.awayReport == true) {
                        Icon(Icons.Rounded.Bedtime, "Away report", Modifier.size(16.dp))
                    }
                    Text(preview.ifBlank { "View request" }, Modifier.weight(1f), maxLines = 2,
                        overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                    if (rows.size > 1) RelativeTimeText(summary.createdAt)
                }
            }
            if (first.isNote) {
                TextButton(onClick = onReceive, enabled = canReceive, modifier = Modifier.align(Alignment.End)) {
                    Text(if (rows.size > 1) "All received" else "Received")
                }
            }
            DropdownMenu(expanded = menu != null, onDismissRequest = { menu = null }) {
                if (agent != null) {
                    DropdownMenuItem(text = { Text("Edit mark & title…") }, onClick = {
                        menu = null
                        edit(mac.macId, agent, title)
                    })
                    DropdownMenuItem(text = { Text("View Agent") }, onClick = {
                        menu = null
                        openAgent(AgentKey(mac.macId, agent))
                    })
                }
                if (!mac.online) DropdownMenuItem(text = { Text("Temporarily remove") }, onClick = {
                    removing = menu
                    menu = null
                })
            }
        }
    }
    removing?.let { row ->
        RemoveOfflineDialog(onDismiss = { removing = null }, onRemove = { removing = null; onRemove(row) })
    }
}

@Composable
internal fun RemoveOfflineDialog(onDismiss: () -> Unit, onRemove: () -> Unit) {
    AlertDialog(onDismissRequest = onDismiss, title = { Text("Temporarily remove?") },
        text = { Text("This hides the request on this phone only. Your draft stays here and the agent keeps waiting. Pending requests return when the Mac reconnects.") },
        confirmButton = { TextButton(onClick = onRemove) { Text("Temporarily remove") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Back") } })
}
