package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.VolumeOff
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.common.SectionHeaderRow
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SessionMarkLabel
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.protocol.AgentView
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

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
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val awayMacs = state.awayMacIds()
    val groups = remember(state.agents, state.macs, activeFilter) {
        state.macs.values.filter { activeFilter == null || activeFilter == it.macId }
            .flatMap { mac -> state.agents[mac.macId].orEmpty().values.map { mac to it } }
            .sortedByDescending { it.second.lastActivityAt }
            .groupBy { it.second.state }
    }

    Column(modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Agents", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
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
                Icon(Icons.Rounded.DarkMode, if (awayMacs.isEmpty()) "Start Away Mode" else "End All Away")
            }
            Button(
                onClick = { showTask = true },
                shape = CircleShape,
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            ) {
                Icon(Icons.Rounded.Add, null, Modifier.size(20.dp))
                Spacer(Modifier.width(6.dp))
                Text("New Task", fontWeight = FontWeight.Bold)
            }
        }
        Row(
            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TonalPillChip(
                selected = activeFilter == null,
                onClick = { filter = null },
                label = "All",
                modifier = Modifier.semantics { selected = activeFilter == null },
            )
            state.macs.values.forEach { mac ->
                TonalPillChip(
                    selected = activeFilter == mac.macId,
                    onClick = { filter = mac.macId },
                    label = mac.displayName + if (mac.online) "" else " · Offline",
                    leadingIcon = deviceIconVector(mac.icon),
                    modifier = Modifier.semantics { selected = activeFilter == mac.macId },
                )
            }
        }
        error?.let { Text(it, Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (groups.isEmpty()) item {
                Text(
                    if (state.macs.isEmpty()) "Pair a Mac to see its agents." else "No agent sessions here yet.",
                    Modifier.padding(vertical = 32.dp), color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            for (phase in listOf("waiting", "working", "idle", "ended")) {
                val rows = groups[phase] ?: continue
                item(key = phase) {
                    SectionHeaderRow(
                        title = phase.replaceFirstChar { it.uppercase() },
                        modifier = Modifier.padding(top = 8.dp),
                        statusDotColor = phaseColor(phase),
                        badge = rows.size.toString(),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                items(rows, key = { (mac, agent) -> "${mac.macId}|${agent.key}" }) { (mac, agent) ->
                    val key = AgentKey(mac.macId, agent.key)
                    val edit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf { it.isNotBlank() }) }
                    val isSelected = selectedAgent == key
                    TonalCard(selected = isSelected) {
                        Column(
                            Modifier.fillMaxWidth().combinedClickable(
                                onClick = { onSelectAgent(key) },
                                onLongClickLabel = "Edit session mark and title",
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

    if (showAway) AwayModeSheet(controller, state, onDismiss = { showAway = false })
    if (showTask) NewTaskSheet(controller, state, onDismiss = { showTask = false }) { key ->
        showTask = false
        filter = null
        onSelectAgent(key)
    }
}

internal suspend fun agentAction(onError: (String) -> Unit, action: suspend () -> Unit) {
    try {
        action()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (e: Exception) {
        onError(e.message ?: "The Mac could not complete this action.")
    }
}

internal fun EngineState.isFollowing(key: AgentKey, agent: AgentView) =
    follows[key.macId]?.contains(key.agentKey) ?: agent.followed

@Composable
internal fun phaseColor(phase: String) = when (phase) {
    "waiting" -> AskHumanColors.AttentionOrange
    "working" -> MaterialTheme.colorScheme.primary
    else -> MaterialTheme.colorScheme.onSurfaceVariant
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
                    if (!mac.online) "Offline" else null).filter { it.isNotBlank() }.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = if (selected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (followed) Icon(Icons.Rounded.Notifications, "Following completion", Modifier.size(20.dp))
    }
}

@Composable
internal fun RequestChip(macId: String, agent: AgentView, onOpenRequest: (RequestKey) -> Unit) {
    val id = agent.waitingRequestId ?: return
    Surface(
        onClick = { onOpenRequest(RequestKey(macId, id)) },
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = AskHumanColors.AttentionOrange.copy(alpha = 0.12f),
        contentColor = LocalContentColor.current,
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.AutoMirrored.Outlined.HelpOutline, null, Modifier.size(20.dp), AskHumanColors.AttentionOrange)
            Text(
                agent.waitingPreview?.takeIf { it.isNotBlank() } ?: "Open request",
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
            "incomplete" -> AskHumanColors.AttentionOrange
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        }
        val label = outcome.orEmpty().replaceFirstChar { it.uppercase() }
        val reason = result?.reason?.takeIf { it.isNotBlank() } ?: result?.summary
        AgentPill(if (outcome == "interrupted") Icons.Rounded.StopCircle else Icons.Rounded.ErrorOutline,
            listOfNotNull(label, reason).joinToString(" · "), color)
    }
    if (agent.silent || agent.waitingSupervisor || agent.supervisorSessionId != null || agent.parentSessionId != null) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            when {
                agent.silent -> AgentPill(Icons.AutoMirrored.Outlined.VolumeOff, "Silent")
                agent.waitingSupervisor -> AgentPill(Icons.Rounded.Schedule, "Waiting for supervisor")
                agent.supervisorSessionId != null -> AgentPill(Icons.Rounded.AccountTree, "Supervised")
                agent.parentSessionId != null -> AgentPill(Icons.Rounded.LinkOff, "Detached")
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
    Surface(shape = MaterialTheme.shapes.medium, color = tint.copy(alpha = 0.10f), contentColor = tint) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelMedium, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}
