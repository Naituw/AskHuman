package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.ComputerMode
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.protocol.AgentView
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentsScreen(
    controller: AppController,
    state: EngineState,
    selectedAgent: AgentKey? = null,
    onSelectAgent: (AgentKey) -> Unit,
    onOpenRequest: (RequestKey) -> Unit,
    onEditSessionMark: (macId: String, agentKey: String, currentTitle: String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    var filter by rememberSaveable { mutableStateOf<String?>(null) }
    val activeFilter = filter?.takeIf { state.macs.size > 1 && it in state.macs }
    var showAway by rememberSaveable { mutableStateOf(false) }
    var showTask by rememberSaveable { mutableStateOf(false) }
    var resumeId by rememberSaveable { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<Int?>(null) }
    var refreshing by remember { mutableStateOf(false) }
    val launches = viewModel { AgentLaunches(controller) }
    val unresolved = launches.unresolved(state)
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(state.tasks, state.agents) {
        if (launches.reconcile(state)) haptics.performHapticFeedback(HapticFeedbackType.Confirm)
    }
    val visibleMacs = remember(state.macs, activeFilter) {
        state.macs.values.filter { activeFilter == null || activeFilter == it.macId }
    }
    val syncing = remember(state.connection, visibleMacs, state.agents) {
        visibleMacs.any { mac ->
            state.connection == ConnectionState.Connecting || mac.syncDeferred || (mac.online && mac.macId !in state.agents)
        }
    }
    val scope = rememberCoroutineScope()
    val activeModes = remember(state.macs) { state.activeModes() }
    val groups = remember(state.agents, visibleMacs) {
        visibleMacs.flatMap { mac -> state.agents[mac.macId].orEmpty().values.map { mac to it } }
            .sortedByDescending { it.second.lastActivityAt }
            .groupBy { it.second.effectivePhase }
    }

    val openTask = { resumeId = null; showTask = true }
    Column(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        CalmTopBar(
            title = {
                SyncTitle(
                    title = stringResource(R.string.tab_agents),
                    syncing = syncing,
                    reconnecting = state.connection == ConnectionState.Connecting,
                )
            },
            actions = {
                if (state.macs.size > 1) {
                    MacFilterMenu(state, activeFilter) { filter = it }
                }
                if (state.macs.values.any { it.caps.away }) {
                    val single = activeModes.singleOrNull()
                    val manage = activeModes.isNotEmpty() && single?.online != true
                    val paused = single?.mode == ComputerMode.PAUSED
                    IconButton(onClick = {
                        if (single == null || !single.online) showAway = true
                        else scope.launch {
                            error = null
                            agentAction({ error = it }) { controller.backend.setMode(listOf(single.macId), ComputerMode.NORMAL) }
                        }
                    }) {
                        Icon(
                            when {
                                manage -> Icons.Rounded.Tune
                                paused -> Icons.Rounded.Pause
                                single != null -> Icons.Rounded.DarkMode
                                else -> Icons.Outlined.DarkMode
                            },
                            stringResource(when {
                                manage -> R.string.mode_manage
                                paused -> R.string.mode_resume
                                single != null -> R.string.action_end_away
                                else -> R.string.mode_title
                            }),
                            tint = if (single?.mode == ComputerMode.AWAY) MaterialTheme.colorScheme.tertiary
                                else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                IconButton(onClick = openTask) {
                    Icon(Icons.Rounded.Add, stringResource(R.string.action_new_task), tint = MaterialTheme.colorScheme.primary)
                }
            },
        )
        error?.let { Text(stringResource(it), Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
        PullToRefreshBox(
            modifier = Modifier.fillMaxSize(),
            isRefreshing = refreshing,
            onRefresh = {
                refreshing = true
                error = null
                scope.launch {
                    try {
                        agentAction({ error = it }) {
                            val backend = controller.backend
                            backend.reconnect()
                            backend.state.first { it.connection != ConnectionState.Connecting }
                        }
                    } finally {
                        refreshing = false
                    }
                }
            },
        ) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
            ) {
                if (activeFilter != null) item(key = "filter", contentType = "filter") {
                    FilterActiveRow(
                        state.macs.getValue(activeFilter).displayName,
                        { filter = null },
                        Modifier.animateItem().padding(bottom = 8.dp),
                    )
                }
                if (unresolved.isNotEmpty()) {
                    item(key = "hdr|tasks", contentType = "header") {
                        CalmSectionTitle(
                            title = stringResource(R.string.new_task_title), leadingIcon = Icons.Rounded.RocketLaunch,
                            trailing = unresolved.size.toString(),
                            modifier = Modifier.padding(top = 8.dp, bottom = 4.dp),
                        )
                    }
                    items(unresolved, key = { "task|${it.clientMsgId}" }, contentType = { "task" }) { status ->
                        val launch = launches.request(state, status.clientMsgId)
                        Box(Modifier.padding(bottom = 8.dp)) {
                            LaunchRow(
                                status, launch, state.macs[launch?.macId]?.displayName,
                                onOpen = { resumeId = status.clientMsgId; showTask = true },
                                onDismiss = { launches.dismiss(status.clientMsgId) },
                            )
                        }
                    }
                }
                if (groups.isEmpty() && unresolved.isEmpty()) item(key = "empty", contentType = "empty") {
                    val paired = state.macs.isNotEmpty()
                    if (syncing) SkeletonListPlaceholder()
                    else CalmEmptyState(
                        icon = Icons.Rounded.SmartToy,
                        title = stringResource(if (paired) R.string.agents_empty_paired else R.string.agents_empty_unpaired),
                        modifier = Modifier.fillParentMaxHeight(0.75f),
                        actionLabel = if (paired) stringResource(R.string.action_new_task) else null,
                        onAction = openTask,
                    )
                }
                for (phase in listOf("waiting", "working", "idle", "ended")) {
                    val rows = groups[phase] ?: continue
                    item(key = "hdr|$phase", contentType = "header") {
                        CalmSectionTitle(
                            title = phaseLabel(phase),
                            statusDotColor = phaseColor(phase),
                            trailing = rows.size.toString(),
                            modifier = Modifier.padding(top = 8.dp, bottom = 4.dp),
                        )
                    }
                    itemsIndexed(
                        items = rows,
                        key = { _, (mac, agent) -> "${mac.macId}|${agent.key}" },
                        contentType = { _, _ -> "agent" },
                    ) { index, (mac, agent) ->
                        val id = remember(mac.macId, agent.key) { AgentKey(mac.macId, agent.key) }
                        val isSelected = selectedAgent == id
                        GroupedLazyRow(
                            index = index,
                            count = rows.size,
                            containerColor = if (isSelected) MaterialTheme.colorScheme.primaryContainer
                            else MaterialTheme.colorScheme.surfaceContainerLowest,
                            dividerLeadingInset = 64.dp,
                        ) {
                            AgentRow(
                                mac, agent, state.isFollowing(id, agent), isSelected,
                                onSelect = { onSelectAgent(id) },
                                onEdit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf(String::isNotBlank)) },
                                onOpenRequest = onOpenRequest,
                            )
                        }
                    }
                }
            }
        }
    }

    if (showAway) AwayModeSheet(controller, state, onDismiss = { showAway = false })
    if (showTask) {
        val resume = remember(resumeId) { resumeId?.let { launches.request(state, it) } }
        NewTaskSheet(controller, state, launches, resume, onDismiss = { showTask = false }) { key ->
            showTask = false
            filter = null
            onSelectAgent(key)
        }
    }
}

@Composable
private fun MacFilterMenu(state: EngineState, filter: String?, choose: (String?) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { expanded = true }) {
            Icon(
                Icons.Rounded.FilterList, stringResource(R.string.filter_menu),
                tint = if (filter != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        DropdownMenu(expanded, onDismissRequest = { expanded = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.inbox_filter_all)) },
                modifier = Modifier.semantics { selected = filter == null },
                trailingIcon = { if (filter == null) Icon(Icons.Rounded.Check, null) },
                onClick = { expanded = false; choose(null) },
            )
            state.macs.values.forEach { mac ->
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(mac.displayName, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            if (!mac.online) Text(stringResource(R.string.status_offline), style = MaterialTheme.typography.bodySmall)
                        }
                    },
                    modifier = Modifier.semantics { selected = filter == mac.macId },
                    leadingIcon = { Icon(deviceIconVector(mac.icon), null) },
                    trailingIcon = { if (filter == mac.macId) Icon(Icons.Rounded.Check, null) },
                    onClick = { expanded = false; choose(mac.macId) },
                )
            }
        }
    }
}

@Composable
private fun AgentRow(
    mac: MacRuntimeState, agent: AgentView, followed: Boolean, isSelected: Boolean,
    onSelect: () -> Unit, onEdit: () -> Unit, onOpenRequest: (RequestKey) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxWidth()
            .background(if (isSelected) colors.primaryContainer else Color.Transparent)
            .semantics { selected = isSelected }
            .combinedClickable(
                onClick = onSelect, onLongClickLabel = stringResource(R.string.inbox_edit_mark), onLongClick = onEdit,
            )
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        AgentIdentity(mac, agent, followed, selected = isSelected, compact = true)
        if (agent.state == "waiting") RequestChip(mac.macId, agent, onOpenRequest, Modifier.padding(start = 50.dp))
        if (agent.state == "working") agent.currentTool?.takeIf(String::isNotBlank)?.let {
            Row(
                Modifier.padding(start = 50.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(Icons.Rounded.Terminal, null, Modifier.size(15.dp), colors.onSurfaceVariant)
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        AgentBadges(agent, maxLines = 2, modifier = Modifier.padding(start = 50.dp))
    }
}

internal suspend fun agentAction(onError: (Int) -> Unit, action: suspend () -> Unit) {
    try {
        action()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        onError(R.string.error_action_failed)
    }
}

internal fun EngineState.isFollowing(key: AgentKey, agent: AgentView) =
    follows[key.macId]?.contains(key.agentKey) ?: agent.followed

internal val AgentView.isWaitingChildren: Boolean
    get() = state != "ended" && state != "waiting" && quiescence == "waitingChildren"

internal val AgentView.isParkedOnBackground: Boolean
    get() = state != "ended" && state != "waiting" && quiescence == "parkedOnBackground"

internal val AgentView.isWaitingOnBackgroundWork: Boolean
    get() = isWaitingChildren || isParkedOnBackground

internal val AgentView.effectivePhase: String
    get() = when (state) {
        "ended", "waiting", "working" -> state
        else -> if (isWaitingOnBackgroundWork) "working" else "idle"
    }

internal val AgentView.backgroundWaitLabel: Int?
    get() = if (state == "idle" && isWaitingOnBackgroundWork) {
        if (isWaitingChildren) R.string.agents_badge_waiting_children else R.string.agents_badge_parked_background
    } else null

@Composable
internal fun phaseLabel(phase: String) = stringResource(when (phase) {
    "waiting" -> R.string.agents_phase_waiting
    "working" -> R.string.agents_phase_working
    "ended" -> R.string.agents_phase_ended
    else -> R.string.agents_phase_idle
})

@Composable
internal fun phaseColor(phase: String): Color {
    val dark = isSystemInDarkTheme()
    return when (phase) {
        "waiting" -> AskHumanColors.attentionForeground(dark)
        "working" -> AskHumanColors.successForeground(dark)
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AgentIdentity(
    mac: MacRuntimeState,
    agent: AgentView,
    followed: Boolean,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    compact: Boolean = false,
) {
    val mark = mac.marks[agent.key]
    val cardColor = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainerLowest
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        SessionAvatarWithMark(
            agentKind = agent.kind,
            mark = mark,
            size = if (compact) 38.dp else 42.dp,
            showLabel = false,
            cutoutColor = cardColor,
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            val heading = agent.title.ifBlank { agent.spawnLabel ?: agent.kindLabel }
            if (compact) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        heading,
                        Modifier.weight(1f, fill = false),
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    SessionMarkLabel(mark)
                }
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(
                        heading, Modifier.align(Alignment.CenterVertically),
                        style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    )
                    SessionMarkLabel(mark, Modifier.align(Alignment.CenterVertically))
                }
            }
            val offlineLabel = if (!mac.online) stringResource(R.string.status_offline) else null
            val subtitle = remember(offlineLabel, agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel) {
                listOfNotNull(offlineLabel, agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel)
                    .filter { it.isNotBlank() }.joinToString(" · ")
            }
            Text(
                subtitle,
                style = MaterialTheme.typography.bodySmall,
                maxLines = if (compact) 1 else 2, overflow = TextOverflow.Ellipsis,
                color = if (selected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (followed) Icon(Icons.Rounded.Notifications, stringResource(R.string.agents_following_desc), Modifier.size(20.dp))
    }
}

@Composable
internal fun RequestChip(
    macId: String, agent: AgentView, onOpenRequest: (RequestKey) -> Unit, modifier: Modifier = Modifier,
) {
    val id = agent.waitingRequestId ?: return
    val tint = phaseColor("waiting")
    Row(
        modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.agents_open_request)) {
            onOpenRequest(RequestKey(macId, id))
        }.heightIn(min = 48.dp).padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(Icons.AutoMirrored.Rounded.HelpOutline, null, Modifier.size(16.dp), tint)
        Text(
            agent.waitingPreview?.takeIf { it.isNotBlank() } ?: stringResource(R.string.agents_open_request),
            modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
        Icon(Icons.Rounded.ChevronRight, null, Modifier.size(18.dp), tint)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AgentBadges(agent: AgentView, maxLines: Int = Int.MAX_VALUE, modifier: Modifier = Modifier) {
    val result = agent.lastTurnResult
    val outcome = result?.outcome ?: if (agent.lastTurnFailed) "failed" else null
    if (agent.effectivePhase in listOf("idle", "ended") && outcome in listOf("failed", "incomplete", "interrupted")) {
        val color = when (outcome) {
            "failed" -> MaterialTheme.colorScheme.error
            "incomplete" -> phaseColor("waiting")
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        }
        val label = stringResource(when (outcome) {
            "interrupted" -> R.string.history_outcome_cancelled
            else -> R.string.error_action_failed
        })
        val reason = result?.reason?.takeIf { it.isNotBlank() } ?: result?.summary
        Box(modifier) {
            AgentPill(if (outcome == "interrupted") Icons.Rounded.StopCircle else Icons.Rounded.ErrorOutline,
                listOfNotNull(label, reason).joinToString(" · "), color, maxLines)
        }
    }
    agent.backgroundWaitLabel?.let { label ->
        Box(modifier) {
            AgentPill(
                if (agent.isWaitingChildren) Icons.Rounded.AccountTree else Icons.Rounded.Schedule,
                stringResource(label),
                tint = MaterialTheme.colorScheme.primary,
                maxLines = maxLines,
            )
        }
    }
    if (agent.silent || agent.waitingSupervisor || agent.supervisorSessionId != null || agent.parentSessionId != null) {
        FlowRow(modifier = modifier, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            when {
                agent.silent -> AgentPill(Icons.AutoMirrored.Rounded.VolumeOff, stringResource(R.string.agents_badge_silent))
                agent.waitingSupervisor -> AgentPill(Icons.Rounded.Schedule, stringResource(R.string.agents_badge_waiting_supervisor))
                agent.supervisorSessionId != null -> AgentPill(Icons.Rounded.AccountTree, stringResource(R.string.agents_badge_supervised))
                agent.parentSessionId != null -> AgentPill(Icons.Rounded.LinkOff, stringResource(R.string.agents_badge_detached))
            }
            agent.spawnLabel?.takeIf { it.isNotBlank() && agent.title.isNotBlank() && it != agent.title }?.let {
                AgentPill(Icons.Rounded.Terminal, it, maxLines = maxLines)
            }
        }
    }
}

@Composable
internal fun AgentPill(
    icon: ImageVector,
    text: String,
    tint: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    maxLines: Int = Int.MAX_VALUE,
) {
    val containerAlpha = if (isSystemInDarkTheme()) 0.15f else 0.10f
    Surface(shape = MaterialTheme.shapes.medium, color = tint.copy(alpha = containerAlpha), contentColor = tint) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelMedium, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}
