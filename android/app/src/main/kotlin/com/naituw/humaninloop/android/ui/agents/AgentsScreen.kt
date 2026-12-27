package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SectionHeaderRow
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SessionMarkLabel
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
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
    val activeFilter = filter?.takeIf { it in state.macs }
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
    val visibleMacs = state.macs.values.filter { activeFilter == null || activeFilter == it.macId }
    val syncing = visibleMacs.any { mac ->
        state.connection == ConnectionState.Connecting || mac.syncDeferred || (mac.online && mac.macId !in state.agents)
    }
    val scope = rememberCoroutineScope()
    val awayMacs = state.awayMacIds()
    val groups = remember(state.agents, state.macs, activeFilter) {
        visibleMacs.flatMap { mac -> state.agents[mac.macId].orEmpty().values.map { mac to it } }
            .sortedByDescending { it.second.lastActivityAt }
            .groupBy { it.second.state }
    }

    Column(modifier.fillMaxSize()) {
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val compact = maxWidth < 380.dp * LocalDensity.current.fontScale
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    stringResource(R.string.tab_agents), Modifier.weight(1f),
                    style = if (compact) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall,
                )
                FilledTonalIconButton(
                    onClick = {
                        if (awayMacs.isEmpty()) showAway = true
                        else scope.launch {
                            error = null
                            agentAction({ error = it }) { controller.backend.setAway(awayMacs, false) }
                        }
                    },
                    colors = IconButtonDefaults.filledTonalIconButtonColors(
                        containerColor = if (awayMacs.isEmpty()) MaterialTheme.colorScheme.surfaceContainerHigh
                        else MaterialTheme.colorScheme.tertiary,
                        contentColor = if (awayMacs.isEmpty()) MaterialTheme.colorScheme.onSurfaceVariant
                        else MaterialTheme.colorScheme.onTertiary,
                    ),
                ) {
                    Icon(Icons.Rounded.DarkMode, stringResource(
                        if (awayMacs.isEmpty()) R.string.agents_start_away else R.string.agents_end_all_away,
                    ))
                }
                val newTask = stringResource(R.string.action_new_task)
                val openTask = { resumeId = null; showTask = true }
                if (compact) {
                    FilledIconButton(onClick = openTask) { Icon(Icons.Rounded.Add, newTask) }
                } else {
                    Button(onClick = openTask, shape = CircleShape, contentPadding = PaddingValues(horizontal = 16.dp)) {
                        Icon(Icons.Rounded.Add, null, Modifier.size(20.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(newTask, fontWeight = FontWeight.Bold)
                    }
                }
            }
        }
        Row(
            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TonalPillChip(
                selected = activeFilter == null,
                onClick = { filter = null },
                label = stringResource(R.string.inbox_filter_all),
                modifier = Modifier.semantics { selected = activeFilter == null },
            )
            state.macs.values.forEach { mac ->
                TonalPillChip(
                    selected = activeFilter == mac.macId,
                    onClick = { filter = mac.macId },
                    label = if (mac.online) mac.displayName else "${mac.displayName} · ${stringResource(R.string.status_offline)}",
                    leadingIcon = deviceIconVector(mac.icon),
                    modifier = Modifier.semantics { selected = activeFilter == mac.macId },
                )
            }
        }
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
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (unresolved.isNotEmpty()) {
                    item {
                        SectionHeaderRow(
                            title = stringResource(R.string.new_task_title), leadingIcon = Icons.Rounded.RocketLaunch,
                            badge = unresolved.size.toString(), tint = MaterialTheme.colorScheme.primary,
                        )
                    }
                    items(unresolved, key = { "task|${it.clientMsgId}" }) { status ->
                        val launch = launches.request(state, status.clientMsgId)
                        LaunchRow(
                            status, launch, state.macs[launch?.macId]?.displayName,
                            onOpen = { resumeId = status.clientMsgId; showTask = true },
                            onDismiss = { launches.dismiss(status.clientMsgId) },
                        )
                    }
                }
                if (groups.isEmpty() && unresolved.isEmpty()) item {
                    Row(
                        Modifier.fillMaxWidth().padding(vertical = 32.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        if (syncing && !refreshing) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        Text(
                            stringResource(when {
                                state.macs.isEmpty() -> R.string.agents_empty_unpaired
                                syncing -> R.string.agents_loading
                                else -> R.string.agents_empty_paired
                            }),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                for (phase in listOf("waiting", "working", "idle", "ended")) {
                    val rows = groups[phase] ?: continue
                    item(key = phase) {
                        PhasePill(phase, rows.size, Modifier.padding(top = 8.dp))
                    }
                    items(rows, key = { (mac, agent) -> "${mac.macId}|${agent.key}" }) { (mac, agent) ->
                        val key = AgentKey(mac.macId, agent.key)
                        val edit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf { it.isNotBlank() }) }
                        val isSelected = selectedAgent == key
                        TonalCard(selected = isSelected) {
                            Column(
                                Modifier.fillMaxWidth().combinedClickable(
                                    onClick = { onSelectAgent(key) },
                                    onLongClickLabel = stringResource(R.string.inbox_edit_mark),
                                    onLongClick = edit,
                                ).padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                AgentIdentity(mac, agent, state.isFollowing(key, agent), selected = isSelected)
                                agent.currentTool?.takeIf { phase == "working" }?.let {
                                    AgentPill(
                                        Icons.Rounded.Terminal, it,
                                        tint = if (isSelected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.primary,
                                        maxLines = 2,
                                    )
                                }
                                AgentBadges(agent)
                                RequestChip(mac.macId, agent, onOpenRequest)
                            }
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

@Composable
private fun phaseLabel(phase: String) = stringResource(when (phase) {
    "waiting" -> R.string.agents_phase_waiting
    "working" -> R.string.agents_phase_working
    "ended" -> R.string.agents_phase_ended
    else -> R.string.agents_phase_idle
})

@Composable
private fun phaseColor(phase: String): Color {
    val dark = isSystemInDarkTheme()
    return when (phase) {
        "waiting" -> AskHumanColors.attentionForeground(dark)
        "working" -> AskHumanColors.successForeground(dark)
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
}

@Composable
internal fun PhasePill(phase: String, count: Int? = null, modifier: Modifier = Modifier) {
    val tint = phaseColor(phase)
    val fill = tint.copy(alpha = if (isSystemInDarkTheme()) 0.12f else 0.04f)
        .compositeOver(MaterialTheme.colorScheme.surfaceContainerLowest)
    Surface(modifier, shape = CircleShape, color = fill, contentColor = tint) {
        Row(
            Modifier.padding(horizontal = 10.dp, vertical = 5.dp).semantics(mergeDescendants = true) {},
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(Modifier.size(7.dp).background(tint, CircleShape))
            Text(phaseLabel(phase), style = MaterialTheme.typography.labelLarge)
            if (count != null) Text(count.toString(), style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
internal fun AgentIdentity(
    mac: MacRuntimeState,
    agent: AgentView,
    followed: Boolean,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
) {
    val mark = mac.marks[agent.key]
    val cardColor = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainerLowest
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        SessionAvatarWithMark(
            agentKind = agent.kind,
            mark = mark,
            size = 44.dp,
            showLabel = false,
            cutoutColor = cardColor,
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    agent.title.ifBlank { agent.spawnLabel ?: agent.kindLabel }, Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                SessionMarkLabel(mark)
            }
            Text(
                listOfNotNull(agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel,
                    if (!mac.online) stringResource(R.string.status_offline) else null).filter { it.isNotBlank() }.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = if (selected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (followed) Icon(Icons.Rounded.Notifications, stringResource(R.string.agents_following_desc), Modifier.size(20.dp))
    }
}

@Composable
internal fun RequestChip(macId: String, agent: AgentView, onOpenRequest: (RequestKey) -> Unit) {
    val id = agent.waitingRequestId ?: return
    Surface(
        onClick = { onOpenRequest(RequestKey(macId, id)) },
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = phaseColor("waiting").copy(alpha = 0.12f),
        contentColor = LocalContentColor.current,
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.AutoMirrored.Rounded.HelpOutline, null, Modifier.size(20.dp), phaseColor("waiting"))
            Text(
                agent.waitingPreview?.takeIf { it.isNotBlank() } ?: stringResource(R.string.agents_open_request),
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.labelLarge,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Icon(Icons.Rounded.ChevronRight, null, Modifier.size(20.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AgentBadges(agent: AgentView) {
    val result = agent.lastTurnResult
    val outcome = result?.outcome ?: if (agent.lastTurnFailed) "failed" else null
    if (agent.state in listOf("idle", "ended") && outcome in listOf("failed", "incomplete", "interrupted")) {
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
        AgentPill(if (outcome == "interrupted") Icons.Rounded.StopCircle else Icons.Rounded.ErrorOutline,
            listOfNotNull(label, reason).joinToString(" · "), color)
    }
    if (agent.silent || agent.waitingSupervisor || agent.supervisorSessionId != null || agent.parentSessionId != null) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            when {
                agent.silent -> AgentPill(Icons.AutoMirrored.Rounded.VolumeOff, stringResource(R.string.agents_badge_silent))
                agent.waitingSupervisor -> AgentPill(Icons.Rounded.Schedule, stringResource(R.string.agents_badge_waiting_supervisor))
                agent.supervisorSessionId != null -> AgentPill(Icons.Rounded.AccountTree, stringResource(R.string.agents_badge_supervised))
                agent.parentSessionId != null -> AgentPill(Icons.Rounded.LinkOff, stringResource(R.string.agents_badge_detached))
            }
            agent.spawnLabel?.takeIf { it.isNotBlank() }?.let { AgentPill(Icons.Rounded.Terminal, it) }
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
    Surface(shape = MaterialTheme.shapes.medium, color = tint.copy(alpha = 0.06f), contentColor = tint) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelMedium, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}
