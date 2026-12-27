@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class, androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.OutboxItem
import kotlinx.coroutines.delay

internal val InboxItem.isNote get() = view?.ask?.isNote == true

internal fun InboxItem.noteGroup() = if (!isNote) null else view?.agentKey?.let {
    Triple(macId, summary.project.key, it)
}

internal fun EngineState.syncingRequests(macId: String?) = macs.values.any {
    (macId == null || it.macId == macId) && !it.fullSynced && (it.online || connection == ConnectionState.Connecting)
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

internal val OutboxItem.isNoteReplyRejection get() = failure == "needsWake" || failure == "unavailable"

internal fun EngineState.canReceiveNote(item: InboxItem) =
    !item.hasDraft && submissionFor(item.key)?.isNoteReplyRejection != false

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
    Column(modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.tab_inbox), Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
            ConnectionStatusChip(state.connection)
        }
        if (state.macs.isEmpty()) {
            InboxWelcome(onOpenPairing, onPreview = { controller.setDemoMode(true) })
            return@Column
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
        TrafficReminderBanner(state.trafficReminder)
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            val filters = listOf(R.string.inbox_filter_all, R.string.inbox_filter_questions, R.string.inbox_filter_confirmations)
            filters.forEachIndexed { index, title ->
                TonalPillChip(selected = type == index, onClick = { type = index }, label = stringResource(title),
                    modifier = Modifier.semantics { selected = type == index })
            }
            if (state.macs.size > 1) {
                Spacer(Modifier.width(4.dp))
                state.macs.values.forEach { mac ->
                    TonalPillChip(selected = macId == mac.macId,
                        onClick = { selectedMac = mac.macId.takeUnless { it == macId } },
                        modifier = Modifier.semantics { selected = macId == mac.macId },
                        leadingIcon = deviceIconVector(mac.icon), label = mac.displayName)
                }
            }
        }
        val scope = rememberCoroutineScope()
        val haptics = LocalHapticFeedback.current
        var refreshing by remember { mutableStateOf(false) }
        PullToRefreshBox(isRefreshing = refreshing, modifier = Modifier.fillMaxSize(), onRefresh = {
            refreshing = true
            scope.launchUi(context) {
                try {
                    controller.backend.reconnect()
                    delay(600)
                } finally {
                    refreshing = false
                }
            }
        }) {
            if (groups.isEmpty()) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically)) {
                    when {
                        state.syncingRequests(macId) -> {
                            CircularProgressIndicator(Modifier.size(28.dp))
                            Text(stringResource(R.string.inbox_loading))
                        }
                        type != 0 || macId != null -> Text(stringResource(R.string.history_no_matches))
                        else -> {
                            Text(stringResource(R.string.inbox_empty_title), style = MaterialTheme.typography.titleLarge)
                            Text(stringResource(R.string.inbox_empty_body), textAlign = TextAlign.Center,
                                color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
                return@PullToRefreshBox
            }
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                groups.forEach { (group, requests) ->
                    val mac = state.macs[group.first] ?: return@forEach
                    item {
                        SectionHeaderRow(
                            title = "${mac.displayName} · ${requests.first().summary.project.name}",
                            modifier = Modifier.padding(top = 8.dp),
                            leadingIcon = deviceIconVector(mac.icon),
                            badge = if (mac.online) null else stringResource(R.string.status_offline),
                        )
                    }
                    requests.groupBy { it.noteGroup() ?: it.key }.values.forEach { rows ->
                        val first = rows.first()
                        item(key = "${first.macId}/${first.requestId}") {
                            val ready = mac.online && rows.all(state::canReceiveNote)
                            InboxCard(rows, mac, selectedRequest, ready, onOpenRequest, onOpenAgent, onEditSessionMark,
                                onReceive = {
                                    controller.scope.launchUi(context) {
                                        controller.backend.receiveNotes(mac.macId, rows)
                                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                    }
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
}

@Composable
private fun InboxWelcome(onOpenPairing: () -> Unit, onPreview: () -> Unit) {
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        TonalSectionCard(modifier = Modifier.widthIn(max = 420.dp), contentPadding = 24.dp) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                SessionAvatarWithMark(agentKind = "askhuman", size = 64.dp, showLabel = false)
                Spacer(Modifier.height(20.dp))
                Text(stringResource(R.string.onboarding_title), style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
                Text(stringResource(R.string.onboarding_body), Modifier.padding(top = 6.dp),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center)
                Spacer(Modifier.height(24.dp))
                Button(onClick = onOpenPairing, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    shape = CircleShape) {
                    Icon(Icons.Rounded.Add, null, Modifier.size(20.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.action_pair_mac), fontWeight = FontWeight.Bold)
                }
                Spacer(Modifier.height(6.dp))
                TextButton(onClick = onPreview) { Text(stringResource(R.string.demo_mode_button)) }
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
    val cardColor = if (selectedCard) MaterialTheme.colorScheme.primaryContainer
        else MaterialTheme.colorScheme.surfaceContainerLowest
    val secondaryColor = if (selectedCard) {
        MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.78f)
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    TonalCard(selected = selectedCard, containerColor = cardColor) {
        Column(Modifier.combinedClickable(onClick = { open(first.key) }, onLongClick = { menu = first })
            .padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                SessionAvatarWithMark(first.summary.agent.kind, mark, size = 44.dp, showLabel = false,
                    cutoutColor = cardColor)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(title ?: first.summary.agent.label, Modifier.weight(1f, fill = false),
                            maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
                        SessionMarkLabel(mark, Modifier.widthIn(max = 96.dp))
                    }
                    val kind = when {
                        first.isNote && rows.all { it.view?.ask?.awayReport == true } -> stringResource(R.string.inbox_kind_away_report)
                        first.isNote -> stringResource(R.string.inbox_kind_notes)
                        first.summary.kind == "confirm" -> stringResource(R.string.inbox_kind_confirmation)
                        first.summary.escalated -> stringResource(R.string.inbox_kind_escalated)
                        else -> stringResource(R.string.inbox_kind_question)
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("${first.summary.agent.label} · $kind" + if (rows.size > 1) " (${rows.size})" else "",
                            Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium, color = secondaryColor)
                        if (rows.size == 1) RelativeTimeText(first.summary.createdAt, color = secondaryColor)
                    }
                }
                if (agent != null || !mac.online) {
                    IconButton(onClick = { menu = first }, modifier = Modifier.size(48.dp)) {
                        Icon(Icons.Rounded.MoreVert, stringResource(R.string.inbox_request_actions), tint = secondaryColor)
                    }
                }
            }
            Spacer(Modifier.height(10.dp))
            rows.forEachIndexed { index, item ->
                if (index > 0) SoftDivider()
                val summary = item.summary
                val preview = remember(summary) { PreviewLine.make(summary.preview) }
                val rowModifier = if (rows.size == 1) Modifier else Modifier
                    .combinedClickable(onClick = { open(item.key) }, onLongClick = { menu = item })
                    .heightIn(min = 48.dp).padding(vertical = 10.dp)
                Row(rowModifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (item.unread) {
                        val unread = stringResource(R.string.inbox_unread)
                        Box(Modifier.size(8.dp).semantics { contentDescription = unread }
                            .background(MaterialTheme.colorScheme.primary, CircleShape))
                    }
                    if (item.hasDraft) Icon(Icons.Rounded.Edit, stringResource(R.string.inbox_draft), Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.primary)
                    if (rows.size > 1 && item.view?.ask?.awayReport == true) {
                        Icon(Icons.Rounded.Bedtime, stringResource(R.string.inbox_kind_away_report), Modifier.size(16.dp))
                    }
                    Text(preview.ifBlank { stringResource(R.string.inbox_view_request) }, Modifier.weight(1f), maxLines = 2,
                        overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                    if (rows.size > 1) RelativeTimeText(summary.createdAt, color = secondaryColor)
                }
            }
            if (first.isNote) {
                FilledTonalButton(onClick = onReceive, enabled = canReceive, shape = CircleShape,
                    modifier = Modifier.align(Alignment.End).padding(top = 6.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = if (selectedCard) MaterialTheme.colorScheme.surfaceContainerLowest
                            else MaterialTheme.colorScheme.secondaryContainer,
                        contentColor = if (selectedCard) MaterialTheme.colorScheme.onSurface
                            else MaterialTheme.colorScheme.onSecondaryContainer,
                    )) {
                    Text(stringResource(if (rows.size > 1) R.string.action_all_received else R.string.action_received))
                }
            }
            DropdownMenu(expanded = menu != null, onDismissRequest = { menu = null }) {
                if (agent != null) {
                    DropdownMenuItem(text = { Text(stringResource(R.string.inbox_edit_mark)) }, onClick = {
                        menu = null
                        edit(mac.macId, agent, title)
                    })
                    DropdownMenuItem(text = { Text(stringResource(R.string.session_info_view_agent)) }, onClick = {
                        menu = null
                        openAgent(AgentKey(mac.macId, agent))
                    })
                }
                if (!mac.online) DropdownMenuItem(text = { Text(stringResource(R.string.inbox_temp_remove)) }, onClick = {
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
    AlertDialog(onDismissRequest = onDismiss, title = { Text(stringResource(R.string.inbox_temp_remove_title)) },
        text = { Text(stringResource(R.string.inbox_temp_remove_body)) },
        confirmButton = { TextButton(onClick = onRemove) { Text(stringResource(R.string.inbox_temp_remove)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_back)) } })
}
