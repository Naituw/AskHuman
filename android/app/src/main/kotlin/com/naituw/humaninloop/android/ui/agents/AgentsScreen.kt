package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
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
import com.naituw.humaninloop.android.ui.theme.LocalAskHumanDarkTheme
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
    var expandedFolds by rememberSaveable(
        stateSaver = listSaver(save = { it.toList() }, restore = { it.toSet() }),
    ) { mutableStateOf(emptySet<String>()) }
    val sections = remember(state.agents, visibleMacs, expandedFolds) {
        val nodes = visibleMacs.flatMap { mac ->
            state.agents[mac.macId].orEmpty().values.map { AgentNode(mac, it) }
        }
        groupAgentSections(nodes, expandedFolds)
    }
    val railColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.42f)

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
                Modifier.fillMaxSize().testTag("agents_list"),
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
                if (sections.isEmpty() && unresolved.isEmpty()) item(key = "empty", contentType = "empty") {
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
                for (section in sections) {
                    val entries = section.entries
                    item(key = "hdr|${section.id}", contentType = "header") {
                        CalmSectionTitle(
                            title = phaseLabel(section.id),
                            statusDotColor = phaseColor(section.id),
                            trailing = section.count.toString(),
                            modifier = Modifier.padding(top = 8.dp, bottom = 4.dp),
                        )
                    }
                    itemsIndexed(
                        items = entries,
                        key = { _, entry -> entry.id },
                        contentType = { _, entry ->
                            when (entry) {
                                is AgentSectionEntry.Session -> "agent"
                                is AgentSectionEntry.Disclosure -> "agent-fold"
                            }
                        },
                    ) { index, entry ->
                        when (entry) {
                            is AgentSectionEntry.Session -> {
                                val row = entry.row
                                val mac = row.mac
                                val agent = row.agent
                                val id = row.key
                                val isSelected = selectedAgent == id
                                GroupedLazyRow(
                                    index = index,
                                    count = entries.size,
                                    containerColor = if (isSelected) MaterialTheme.colorScheme.primaryContainer
                                    else MaterialTheme.colorScheme.surfaceContainerLowest,
                                    dividerLeadingInset = AgentTreeMetrics.dividerLeadingInsetDp(entry).dp,
                                    overlayTopDivider = true,
                                    rowBackgroundModifier = Modifier.agentTreeGuides(
                                        depth = row.depth,
                                        ancestorGuides = row.ancestorGuides,
                                        isLastSibling = row.isLastSibling,
                                        isAdopted = row.isAdopted,
                                        hasVisibleChildren = row.hasVisibleChildren,
                                        railColor = railColor,
                                        elbowY = AgentTreeMetrics.SESSION_ELBOW_Y_DP.dp,
                                        stemStartY = AgentTreeMetrics.PARENT_STEM_START_Y_DP.dp,
                                    ),
                                ) {
                                    AgentRow(
                                        row = row,
                                        followed = state.isFollowing(id, agent),
                                        isSelected = isSelected,
                                        onSelect = { onSelectAgent(id) },
                                        onEdit = {
                                            onEditSessionMark(
                                                mac.macId,
                                                agent.key,
                                                agent.title.takeIf(String::isNotBlank),
                                            )
                                        },
                                        onOpenRequest = onOpenRequest,
                                    )
                                }
                            }
                            is AgentSectionEntry.Disclosure -> {
                                val foldRow = entry.row
                                GroupedLazyRow(
                                    index = index,
                                    count = entries.size,
                                    containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
                                    dividerLeadingInset = AgentTreeMetrics.dividerLeadingInsetDp(entry).dp,
                                    overlayTopDivider = true,
                                    rowBackgroundModifier = Modifier.agentTreeGuides(
                                        depth = foldRow.depth,
                                        ancestorGuides = foldRow.ancestorGuides,
                                        isLastSibling = foldRow.isLastSibling,
                                        isAdopted = false,
                                        hasVisibleChildren = false,
                                        railColor = railColor,
                                    ),
                                ) {
                                    AgentFoldDisclosureRow(
                                        row = foldRow,
                                        onToggle = {
                                            expandedFolds = if (foldRow.parentId in expandedFolds) {
                                                expandedFolds - foldRow.parentId
                                            } else {
                                                expandedFolds + foldRow.parentId
                                            }
                                        },
                                    )
                                }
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
    row: AgentTreeRow,
    followed: Boolean,
    isSelected: Boolean,
    onSelect: () -> Unit,
    onEdit: () -> Unit,
    onOpenRequest: (RequestKey) -> Unit,
) {
    val mac = row.mac
    val agent = row.agent
    val colors = MaterialTheme.colorScheme
    val contentStart = AgentTreeMetrics.contentStartXDp(row.depth).dp
    val detailIndent = (AgentTreeMetrics.AVATAR_SIZE_DP + AgentTreeMetrics.AVATAR_TEXT_GAP_DP).dp
    Column(
        Modifier.fillMaxWidth()
            .testTag("agent-row-${agent.key}")
            .semantics { selected = isSelected }
            .combinedClickable(
                onClick = onSelect, onLongClickLabel = stringResource(R.string.inbox_edit_mark), onLongClick = onEdit,
            )
            .padding(
                start = contentStart,
                end = AgentTreeMetrics.ROW_START_DP.dp,
                top = AgentTreeMetrics.ROW_VERTICAL_PADDING_DP.dp,
                bottom = AgentTreeMetrics.ROW_VERTICAL_PADDING_DP.dp,
            ),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        AgentIdentity(
            mac = mac,
            agent = agent,
            followed = followed,
            selected = isSelected,
            compact = true,
            childDirectory = row.childDirectory,
        )
        if (agent.state == "waiting") RequestChip(mac.macId, agent, onOpenRequest, Modifier.padding(start = detailIndent))
        if (agent.state == "working") agent.currentTool?.takeIf(String::isNotBlank)?.let {
            Row(
                Modifier.padding(start = detailIndent), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(Icons.Rounded.Terminal, null, Modifier.size(15.dp), colors.onSurfaceVariant)
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        AgentBadges(agent, maxLines = 2, modifier = Modifier.padding(start = detailIndent))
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
    val dark = LocalAskHumanDarkTheme.current
    return when (phase) {
        "waiting" -> AskHumanColors.attentionForeground(dark)
        "working" -> AskHumanColors.successForeground(dark)
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
}

@Composable
private fun agentStatusDotColor(agent: AgentView): Color? {
    val dark = LocalAskHumanDarkTheme.current
    if (agent.isEnded) return null
    if (agent.state == "waiting") return AskHumanColors.attentionForeground(dark)
    if (agent.isWaitingSupervisor) return MaterialTheme.colorScheme.tertiary
    if (agent.state == "working") return AskHumanColors.successForeground(dark)
    if (agent.isWaitingOnBackgroundWork) return MaterialTheme.colorScheme.primary
    return MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.55f)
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
    childDirectory: String? = null,
) {
    val mark = mac.marks[agent.key]
    val cardColor = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainerLowest
    Row(
        modifier.fillMaxWidth(),
        verticalAlignment = if (compact) Alignment.Top else Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(if (compact) AgentTreeMetrics.AVATAR_TEXT_GAP_DP.dp else 12.dp),
    ) {
        SessionAvatarWithMark(
            agentKind = agent.kind,
            mark = mark,
            size = if (compact) AgentTreeMetrics.AVATAR_SIZE_DP.dp else 42.dp,
            showLabel = false,
            cutoutColor = cardColor,
            statusDotColor = if (compact) agentStatusDotColor(agent) else null,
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
            val dirName = remember(childDirectory) { childDirectoryBasename(childDirectory) }
            val subtitle = remember(offlineLabel, dirName, agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel) {
                listOfNotNull(offlineLabel, dirName ?: agent.project.name, agent.kindLabel, mac.displayName, agent.placementLabel)
                    .filter { it.isNotBlank() }.joinToString(" · ")
            }
            val subtitleColor = if (selected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (dirName != null) {
                    Icon(
                        Icons.Rounded.Folder,
                        contentDescription = null,
                        modifier = Modifier.size(13.dp),
                        tint = subtitleColor,
                    )
                }
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = if (compact) 1 else 2, overflow = TextOverflow.Ellipsis,
                    color = subtitleColor,
                )
            }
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
    val collabBadge = agent.collabBadge()
    val spawnLabel = agent.spawnLabel?.takeIf { it.isNotBlank() && agent.title.isNotBlank() && it != agent.title }
    if (collabBadge != null || spawnLabel != null) {
        FlowRow(modifier = modifier, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            when (collabBadge) {
                AgentCollabBadge.SILENT -> AgentPill(Icons.AutoMirrored.Rounded.VolumeOff, stringResource(R.string.agents_badge_silent))
                AgentCollabBadge.WAITING_SUPERVISOR -> AgentPill(Icons.Rounded.Schedule, stringResource(R.string.agents_badge_waiting_supervisor))
                AgentCollabBadge.SUPERVISED -> AgentPill(Icons.Rounded.AccountTree, stringResource(R.string.agents_badge_supervised))
                AgentCollabBadge.DETACHED -> AgentPill(Icons.Rounded.LinkOff, stringResource(R.string.agents_badge_detached))
                AgentCollabBadge.SUB_AGENT -> AgentPill(Icons.Rounded.SubdirectoryArrowRight, stringResource(R.string.agents_badge_sub_agent))
                null -> Unit
            }
            spawnLabel?.let {
                AgentPill(Icons.Rounded.SubdirectoryArrowRight, it, maxLines = maxLines)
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
    val containerAlpha = if (LocalAskHumanDarkTheme.current) 0.15f else 0.10f
    Surface(shape = MaterialTheme.shapes.medium, color = tint.copy(alpha = containerAlpha), contentColor = tint) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelMedium, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}
