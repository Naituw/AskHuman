@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class, androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.inbox

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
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
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.OutboxItem
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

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
    var type by rememberSaveable { mutableIntStateOf(0) }
    var selectedMac by rememberSaveable { mutableStateOf<String?>(null) }
    val macId = selectedMac?.takeIf { state.macs.size > 1 && it in state.macs }
    val filtered = type != 0 || macId != null
    val filters = listOf(R.string.inbox_filter_all, R.string.inbox_filter_questions, R.string.inbox_filter_confirmations)
    fun clearFilter() {
        type = 0
        selectedMac = null
    }
    Column(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        CalmTopBar(
            title = {
                SyncTitle(
                    title = stringResource(R.string.tab_inbox),
                    syncing = state.syncingRequests(macId),
                    reconnecting = state.connection == ConnectionState.Connecting,
                )
            },
            actions = {
                if (state.macs.isNotEmpty()) {
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        IconButton(onClick = { menu = true }) {
                            Icon(Icons.Rounded.FilterList, stringResource(R.string.filter_menu),
                                tint = if (filtered) MaterialTheme.colorScheme.primary else LocalContentColor.current)
                        }
                        DropdownMenu(menu, { menu = false }) {
                            filters.forEachIndexed { index, label ->
                                FilterOption(stringResource(label), if (index == 0) !filtered else type == index) {
                                    type = index
                                    if (index == 0) selectedMac = null
                                    menu = false
                                }
                            }
                            if (state.macs.size > 1) {
                                SoftDivider()
                                state.macs.values.forEach { mac ->
                                    FilterOption(mac.displayName, mac.macId == macId) {
                                        selectedMac = mac.macId.takeUnless { it == macId }
                                        menu = false
                                    }
                                }
                            }
                        }
                    }
                }
            },
        )
        if (state.macs.isEmpty()) {
            InboxWelcome(onOpenPairing, onPreview = { controller.setDemoMode(true) })
            return@Column
        }
        val groups = remember(state.inbox, type, macId) {
            state.visibleRequests().filter {
                (macId == null || it.macId == macId) && when (type) {
                    1 -> it.summary.kind == "ask" && !it.isNote
                    2 -> it.summary.kind == "confirm"
                    else -> true
                }
            }.groupBy { it.macId to it.summary.project.key }.mapValues { (_, requests) ->
                requests.groupBy { it.noteGroup() ?: it.key }.entries.toList()
            }
        }
        val context = LocalContext.current
        val scope = rememberCoroutineScope()
        val backend = controller.backend
        var refreshing by remember { mutableStateOf(false) }
        PullToRefreshBox(isRefreshing = refreshing, modifier = Modifier.fillMaxSize(), onRefresh = {
            refreshing = true
            scope.launchUi(context) {
                try {
                    val online = state.macs.values.filter { it.online && (macId == null || it.macId == macId) }
                    backend.reconnect()
                    withTimeoutOrNull(2_500) {
                        backend.state.first { latest ->
                            // The broker reconnects before the Macs announce themselves and send snapshots.
                            when (latest.connection) {
                                is ConnectionState.Error -> true
                                is ConnectionState.Connected -> !latest.syncingRequests(macId) &&
                                    latest.macs.values.any { (macId == null || it.macId == macId) && it.fullSynced } &&
                                    online.all { latest.macs[it.macId]?.fullSynced != false }
                                else -> false
                            }
                        }
                    }
                } finally {
                    refreshing = false
                }
            }
        }) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
            ) {
                if (filtered) item("filter", contentType = "filter") {
                    val activeFilterLabel = listOfNotNull(
                        if (type != 0) stringResource(filters[type]) else null,
                        state.macs[macId]?.displayName,
                    ).joinToString(" · ")
                    FilterActiveRow(
                        label = activeFilterLabel,
                        onClear = ::clearFilter,
                        modifier = Modifier.animateItem().padding(bottom = 10.dp),
                    )
                }
                if (state.trafficReminder != null) item("traffic", contentType = "banner") {
                    TrafficReminderBanner(state.trafficReminder, Modifier.animateItem().padding(bottom = 10.dp))
                }
                if (state.connection is ConnectionState.Error) item("connection", contentType = "banner") {
                    CalmNoticeRow(Icons.Rounded.CloudOff, MaterialTheme.colorScheme.error,
                        stringResource(R.string.status_connection_error), Modifier.animateItem().padding(bottom = 10.dp),
                        actionLabel = stringResource(R.string.action_reconnect),
                        onAction = { scope.launchUi(context) { backend.reconnect() } })
                }
                if (groups.isEmpty() && state.connection !is ConnectionState.Error) item("empty", contentType = "empty") {
                    val emptyMod = Modifier.fillParentMaxHeight(0.72f).animateItem()
                    when {
                        state.syncingRequests(macId) -> SkeletonListPlaceholder(rows = 3, modifier = Modifier.animateItem())
                        state.macs.values.none { it.online && (macId == null || it.macId == macId) } ->
                            CalmEmptyState(Icons.Rounded.CloudOff, stringResource(R.string.mac_offline_banner),
                                emptyMod, actionLabel = stringResource(R.string.action_reconnect),
                                onAction = { scope.launchUi(context) { backend.reconnect() } })
                        filtered -> CalmEmptyState(Icons.Rounded.FilterListOff, stringResource(R.string.history_no_matches),
                            emptyMod, actionLabel = stringResource(R.string.filter_clear), onAction = ::clearFilter)
                        else -> CalmEmptyState(Icons.Rounded.CheckCircleOutline, stringResource(R.string.inbox_empty_title),
                            emptyMod, body = stringResource(R.string.inbox_empty_body))
                    }
                }
                val multiple = state.macs.size > 1
                groups.forEach { (group, rowEntries) ->
                    val mac = state.macs[group.first] ?: return@forEach
                    val project = rowEntries.firstOrNull()?.value?.firstOrNull()?.summary?.project ?: return@forEach
                    item(key = "hdr/${mac.macId}/${project.key}", contentType = "header") {
                        CalmSectionTitle(
                            title = if (multiple) "${mac.displayName} · ${project.name}" else project.name,
                            leadingIcon = if (multiple) deviceIconVector(mac.icon) else null,
                            trailing = if (!mac.online) stringResource(R.string.status_offline) else null,
                            modifier = Modifier.padding(top = 10.dp, bottom = 4.dp),
                        )
                    }
                    itemsIndexed(
                        items = rowEntries,
                        key = { _, (id, _) -> "row/${mac.macId}/${project.key}/$id" },
                        contentType = { _, _ -> "inboxRow" },
                    ) { index, (_, notes) ->
                        val picked = notes.any { it.key == selectedRequest }
                        GroupedLazyRow(
                            index = index,
                            count = rowEntries.size,
                            containerColor = if (picked) MaterialTheme.colorScheme.primaryContainer
                            else MaterialTheme.colorScheme.surfaceContainerLowest,
                            dividerLeadingInset = 64.dp,
                        ) {
                            InboxRow(notes, mac, state, selectedRequest, onOpenRequest, onOpenAgent, onEditSessionMark,
                                onReceive = {
                                    controller.scope.launchUi(context) {
                                        backend.receiveNotes(mac.macId, notes)
                                    }
                                },
                                onRemove = {
                                    controller.scope.launchUi(context) {
                                        notes.forEach { backend.dismissOfflineRequest(mac.macId, it.requestId) }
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
private fun FilterOption(label: String, checked: Boolean, onClick: () -> Unit) {
    DropdownMenuItem(
        text = { Text(label, maxLines = 2, overflow = TextOverflow.Ellipsis) },
        modifier = Modifier.semantics { selected = checked },
        trailingIcon = { if (checked) Icon(Icons.Rounded.Check, null, tint = MaterialTheme.colorScheme.primary) },
        onClick = onClick,
    )
}

@Composable
private fun InboxWelcome(onOpenPairing: () -> Unit, onPreview: () -> Unit) {
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(Modifier.widthIn(max = 420.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Image(painterResource(R.drawable.ic_askhuman_app_icon), null,
                Modifier.size(72.dp).clip(RoundedCornerShape(18.dp)))
            Spacer(Modifier.height(20.dp))
            Text(stringResource(R.string.onboarding_title), style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
            Text(stringResource(R.string.onboarding_body), Modifier.padding(top = 6.dp),
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center)
            Spacer(Modifier.height(20.dp))
            GroupedListCard {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    listOf(R.string.onboarding_step_1, R.string.onboarding_step_2, R.string.onboarding_step_3)
                        .forEachIndexed { index, step ->
                            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Box(Modifier.size(22.dp).background(MaterialTheme.colorScheme.primary, CircleShape),
                                    contentAlignment = Alignment.Center) {
                                    Text((index + 1).toString(), style = MaterialTheme.typography.labelMedium,
                                        fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onPrimary)
                                }
                                Text(stringResource(step), style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                }
            }
            Spacer(Modifier.height(20.dp))
            Button(onClick = onOpenPairing, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Text(stringResource(R.string.action_pair_mac), fontWeight = FontWeight.Bold)
            }
            TextButton(onClick = onPreview) { Text(stringResource(R.string.demo_mode_button)) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InboxRow(
    rows: List<InboxItem>, mac: MacRuntimeState, state: EngineState, selectedRequest: RequestKey?,
    open: (RequestKey) -> Unit, openAgent: (AgentKey) -> Unit,
    edit: (String, String, String?) -> Unit, onReceive: () -> Unit, onRemove: () -> Unit,
) {
    val first = rows.first()
    val agent = first.view?.agentKey
    val title = first.view?.sessionTitle?.takeIf(String::isNotBlank) ?: first.summary.sessionTitle?.takeIf(String::isNotBlank)
    val mark = mac.marks[agent]
    val picked = rows.any { it.key == selectedRequest }
    val colors = MaterialTheme.colorScheme
    val surface = if (picked) colors.primaryContainer else colors.surfaceContainerLowest
    val secondary = if (picked) colors.onPrimaryContainer.copy(alpha = 0.78f) else colors.onSurfaceVariant
    val canReceive = first.isNote && mac.online && rows.all(state::canReceiveNote)
    val receiveLabel = stringResource(if (rows.size > 1) R.string.action_all_received else R.string.action_received)
    val canOpenMenu = agent != null || canReceive || !mac.online
    var menu by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    val haptics = LocalHapticFeedback.current
    val swipeAction by rememberUpdatedState {
        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        if (canReceive) onReceive() else if (!mac.online) removing = true
    }
    val swipe = rememberSwipeToDismissBoxState(confirmValueChange = { value ->
        if (value == SwipeToDismissBoxValue.EndToStart) swipeAction()
        false
    })
    Box {
        SwipeToDismissBox(
            state = swipe,
            gesturesEnabled = canReceive || !mac.online,
            enableDismissFromStartToEnd = false,
            enableDismissFromEndToStart = canReceive || !mac.online,
            backgroundContent = {
                if (swipe.dismissDirection == SwipeToDismissBoxValue.EndToStart) {
                    val receivePalette = AskHumanColors.notePalette(awayReport = false)
                    val bg = if (canReceive) receivePalette.swipeBackground(colors.surfaceContainerLowest) else colors.errorContainer
                    val fg = if (canReceive) receivePalette.ink else colors.onErrorContainer
                    Box(Modifier.fillMaxSize().background(bg)
                        .padding(horizontal = 20.dp), contentAlignment = Alignment.CenterEnd) {
                        Icon(if (canReceive) Icons.Rounded.Done else Icons.Rounded.RemoveCircleOutline,
                            if (canReceive) receiveLabel else stringResource(R.string.inbox_temp_remove),
                            tint = fg)
                    }
                } else {
                    Box(Modifier.fillMaxSize())
                }
            },
        ) {
            Row(
                Modifier.fillMaxWidth().background(surface).semantics { selected = picked }
                    .combinedClickable(
                        onClick = { open(first.key) },
                        onLongClickLabel = stringResource(R.string.inbox_request_actions),
                        onLongClick = if (canOpenMenu) ({ menu = true }) else null,
                    )
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box {
                    SessionAvatarWithMark(first.summary.agent.kind, mark, size = 38.dp, showLabel = false, cutoutColor = surface)
                    if (rows.any { it.unread }) {
                        val unread = stringResource(R.string.inbox_unread)
                        Box(Modifier.align(Alignment.TopEnd).offset(x = 3.dp, y = (-3).dp)
                            .background(surface, CircleShape).padding(1.5.dp).size(8.dp)
                            .background(colors.primary, CircleShape).semantics { contentDescription = unread })
                    }
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            Modifier.weight(1f).alignByBaseline(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(title ?: first.summary.agent.label, Modifier.weight(1f, fill = false),
                                maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall,
                                color = if (picked) colors.onPrimaryContainer else colors.onSurface)
                            SessionMarkLabel(mark)
                        }
                        RelativeTimeText(first.summary.createdAt, Modifier.alignByBaseline(),
                            style = MaterialTheme.typography.labelSmall, color = secondary)
                    }
                    val preview = remember(first.summary.preview) { PreviewLine.make(first.summary.preview) }
                    Text(preview.ifBlank { stringResource(R.string.inbox_view_request) }, maxLines = 2,
                        overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium, color = secondary)
                    InboxTags(rows, state)
                }
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (agent != null) {
                DropdownMenuItem(text = { Text(stringResource(R.string.inbox_edit_mark)) }, onClick = {
                    menu = false
                    edit(mac.macId, agent, title)
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.session_info_view_agent)) }, onClick = {
                    menu = false
                    openAgent(AgentKey(mac.macId, agent))
                })
            }
            if (first.isNote && mac.online) {
                DropdownMenuItem(text = { Text(receiveLabel) }, enabled = canReceive, onClick = {
                    menu = false
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onReceive()
                })
            }
            if (!mac.online) DropdownMenuItem(text = { Text(stringResource(R.string.inbox_temp_remove)) }, onClick = {
                menu = false
                removing = true
            })
        }
    }
    if (removing) RemoveOfflineDialog(onDismiss = { removing = false }, onRemove = { removing = false; onRemove() })
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InboxTags(rows: List<InboxItem>, state: EngineState) {
    val first = rows.first()
    val questions = first.view?.ask?.questions.orEmpty().size
    val reports = rows.count { it.view?.ask?.awayReport == true }
    val notes = if (first.isNote) rows.size - reports else 0
    val draft = rows.any { it.hasDraft }
    val failed = remember(state.outbox, rows) { rows.any { state.submissionFor(it.key)?.failure != null } }
    val confirmation = first.summary.kind == "confirm"
    if (!confirmation && !first.isNote && !first.summary.escalated && questions <= 1 && !draft && !failed) return
    val awayPalette = AskHumanColors.notePalette(awayReport = true)
    val notePalette = AskHumanColors.notePalette(awayReport = false)
    val badgeBase = MaterialTheme.colorScheme.surfaceContainerLowest
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (confirmation) InboxTag(stringResource(R.string.inbox_kind_confirmation), MaterialTheme.colorScheme.tertiary)
        if (reports > 0) InboxTag(
            label = stringResource(R.string.inbox_kind_away_report),
            color = awayPalette.ink,
            count = reports,
            containerColor = awayPalette.badgeSurface(badgeBase),
            borderColor = awayPalette.badgeBorder(),
            icon = Icons.Rounded.Bedtime,
        )
        if (notes > 0) InboxTag(
            label = stringResource(if (notes == 1) R.string.note_title else R.string.inbox_kind_notes),
            color = notePalette.ink,
            count = notes,
            containerColor = notePalette.badgeSurface(badgeBase),
            borderColor = notePalette.badgeBorder(),
            icon = Icons.Rounded.MailOutline,
        )
        if (!first.isNote && questions > 1) InboxTag(stringResource(R.string.inbox_filter_questions), count = questions)
        if (first.summary.escalated) InboxTag(stringResource(R.string.inbox_kind_escalated), MaterialTheme.colorScheme.tertiary)
        if (draft) InboxTag(stringResource(R.string.inbox_draft), MaterialTheme.colorScheme.primary)
        if (failed) InboxTag(stringResource(R.string.status_failed), MaterialTheme.colorScheme.error)
    }
}

@Composable
private fun InboxTag(
    label: String,
    color: Color = MaterialTheme.colorScheme.secondary,
    count: Int = 1,
    containerColor: Color = color.copy(alpha = 0.13f),
    borderColor: Color? = null,
    icon: ImageVector? = null,
) {
    Surface(
        shape = CircleShape,
        color = containerColor,
        contentColor = color,
        border = borderColor?.let { BorderStroke(0.75.dp, it) },
    ) {
        Row(
            Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (icon != null) Icon(icon, null, Modifier.size(12.dp))
            Text(if (count > 1) "$label ×$count" else label, style = MaterialTheme.typography.labelSmall)
        }
    }
}

@Composable
internal fun RemoveOfflineDialog(onDismiss: () -> Unit, onRemove: () -> Unit) {
    AlertDialog(onDismissRequest = onDismiss, title = { Text(stringResource(R.string.inbox_temp_remove_title)) },
        text = { Text(stringResource(R.string.inbox_temp_remove_body)) },
        confirmButton = { TextButton(onClick = onRemove) { Text(stringResource(R.string.inbox_temp_remove)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_back)) } })
}
