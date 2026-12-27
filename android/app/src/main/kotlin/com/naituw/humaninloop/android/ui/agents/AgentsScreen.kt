package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.automirrored.outlined.ShowChart
import androidx.compose.material.icons.automirrored.outlined.VolumeOff
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.engine.SessionMarkVocab
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.MarkView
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
        ) {
            Text("Agents", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            IconButton(onClick = {
                if (awayMacs.isEmpty()) showAway = true
                else scope.launch {
                    error = null
                    agentAction({ error = it }) { controller.backend.setAway(awayMacs, false) }
                }
            }) {
                Icon(
                    Icons.Outlined.DarkMode,
                    if (awayMacs.isEmpty()) "Start Away Mode" else "End All Away",
                    tint = if (awayMacs.isEmpty()) LocalContentColor.current else MaterialTheme.colorScheme.tertiary,
                )
            }
            Button(onClick = { showTask = true }) {
                Icon(Icons.Outlined.Add, null, Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text("New Task")
            }
        }
        Row(
            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(activeFilter == null, { filter = null }, { Text("All") })
            state.macs.values.forEach { mac ->
                FilterChip(activeFilter == mac.macId, { filter = mac.macId }, {
                    Text(mac.displayName + if (mac.online) "" else " · Offline")
                })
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
                    Text(
                        "${phase.replaceFirstChar { it.uppercase() }}  ·  ${rows.size}",
                        Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleSmall,
                        color = phaseColor(phase),
                    )
                }
                items(rows, key = { (mac, agent) -> "${mac.macId}|${agent.key}" }) { (mac, agent) ->
                    val key = AgentKey(mac.macId, agent.key)
                    val edit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf { it.isNotBlank() }) }
                    Surface(
                        shape = MaterialTheme.shapes.large,
                        color = if (selectedAgent == key) MaterialTheme.colorScheme.primaryContainer
                        else MaterialTheme.colorScheme.surface,
                    ) {
                        Column(
                            Modifier.fillMaxWidth().combinedClickable(
                                onClick = { onSelectAgent(key) },
                                onLongClickLabel = "Edit session mark and title",
                                onLongClick = edit,
                            ).padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            AgentIdentity(mac, agent, state.isFollowing(key, agent))
                            agent.currentTool?.takeIf { phase == "working" }?.let {
                                Text(it, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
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
internal fun AgentIdentity(mac: MacRuntimeState, agent: AgentView, followed: Boolean, modifier: Modifier = Modifier) {
    val mark = mac.marks[agent.key]
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box {
            Surface(shape = CircleShape, color = MaterialTheme.colorScheme.secondaryContainer, modifier = Modifier.size(40.dp)) {
                Box(contentAlignment = Alignment.Center) {
                    Text(agent.kindLabel.take(1).uppercase(), style = MaterialTheme.typography.titleMedium)
                }
            }
            if (mark != null) {
                MarkBadge(MarkView(mark.glyph, mark.color), Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp))
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    agent.title.ifBlank { agent.spawnLabel ?: agent.kindLabel }, Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                if (mark != null && mark.label.isNotBlank()) {
                    Surface(shape = CircleShape, color = markColor(mark.color)) {
                        Text(mark.label, Modifier.padding(horizontal = 7.dp, vertical = 2.dp), Color.White,
                            style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            Text(
                listOfNotNull(agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel,
                    if (!mac.online) "Offline" else null).filter { it.isNotBlank() }.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (followed) Icon(Icons.Outlined.Notifications, "Following completion", Modifier.size(20.dp))
    }
}

@Composable
internal fun RequestChip(macId: String, agent: AgentView, onOpenRequest: (RequestKey) -> Unit) {
    val id = agent.waitingRequestId ?: return
    AssistChip(
        onClick = { onOpenRequest(RequestKey(macId, id)) },
        label = { Text(agent.waitingPreview?.takeIf { it.isNotBlank() } ?: "Open request", maxLines = 2, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Icon(Icons.AutoMirrored.Outlined.HelpOutline, null, Modifier.size(18.dp), AskHumanColors.AttentionOrange) },
    )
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
        AgentPill(if (outcome == "interrupted") Icons.Outlined.StopCircle else Icons.Outlined.ErrorOutline,
            listOfNotNull(label, reason).joinToString(" · "), color)
    }
    if (agent.silent || agent.waitingSupervisor || agent.supervisorSessionId != null || agent.parentSessionId != null) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            when {
                agent.silent -> AgentPill(Icons.AutoMirrored.Outlined.VolumeOff, "Silent")
                agent.waitingSupervisor -> AgentPill(Icons.Outlined.Schedule, "Waiting for supervisor")
                agent.supervisorSessionId != null -> AgentPill(Icons.Outlined.AccountTree, "Supervised")
                agent.parentSessionId != null -> AgentPill(Icons.Outlined.LinkOff, "Detached")
            }
            agent.spawnLabel?.takeIf { it.isNotBlank() }?.let { AgentPill(Icons.Outlined.Terminal, it) }
        }
    }
}

@Composable
internal fun AgentPill(icon: ImageVector, text: String, tint: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    Surface(shape = MaterialTheme.shapes.medium, color = tint.copy(alpha = 0.10f), contentColor = tint) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelMedium)
        }
    }
}

internal fun markColor(name: String) =
    SessionMarkVocab.colorHex[name]?.let { Color(it or 0xFF000000.toInt()) } ?: AskHumanColors.MutedSlate

@Composable
internal fun MarkBadge(mark: MarkView, modifier: Modifier = Modifier) {
    Surface(modifier.size(22.dp), shape = CircleShape, color = markColor(mark.color), contentColor = Color.White) {
        Box(contentAlignment = Alignment.Center) {
            if (mark.glyph.startsWith("i:")) {
                Icon(markIcon(mark.glyph.drop(2)), mark.glyph.drop(2), Modifier.size(15.dp))
            } else Text(mark.glyph, style = MaterialTheme.typography.labelMedium)
        }
    }
}

internal fun markIcon(name: String): ImageVector = when (name) {
    "square" -> Icons.Outlined.Square
    "triangle" -> Icons.Outlined.ChangeHistory
    "diamond" -> Icons.Outlined.Diamond
    "star" -> Icons.Outlined.Star
    "heart" -> Icons.Outlined.Favorite
    "bolt" -> Icons.Outlined.Bolt
    "flag" -> Icons.Outlined.Flag
    "bookmark" -> Icons.Outlined.Bookmark
    "bug" -> Icons.Outlined.BugReport
    "wrench" -> Icons.Outlined.Build
    "code" -> Icons.Outlined.Code
    "terminal" -> Icons.Outlined.Terminal
    "rocket" -> Icons.Outlined.RocketLaunch
    "flask" -> Icons.Outlined.Science
    "book" -> Icons.AutoMirrored.Outlined.MenuBook
    "chat" -> Icons.AutoMirrored.Outlined.Chat
    "shield" -> Icons.Outlined.Shield
    "gear" -> Icons.Outlined.Settings
    "globe" -> Icons.Outlined.Public
    "phone" -> Icons.Outlined.Smartphone
    "chart" -> Icons.AutoMirrored.Outlined.ShowChart
    "fire" -> Icons.Outlined.LocalFireDepartment
    "moon" -> Icons.Outlined.DarkMode
    else -> Icons.Outlined.Circle
}
