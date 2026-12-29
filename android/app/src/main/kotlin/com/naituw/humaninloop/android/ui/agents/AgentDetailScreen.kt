package com.naituw.humaninloop.android.ui.agents

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.InsertDriveFile
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.MediaHelper
import com.naituw.humaninloop.android.ui.common.AskHumanMotion
import com.naituw.humaninloop.android.ui.common.CalmTopBar
import com.naituw.humaninloop.android.ui.common.GroupedListCard
import com.naituw.humaninloop.android.ui.common.GroupedListDivider
import com.naituw.humaninloop.android.ui.common.LocalPushTransitionRunning
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.engine.WatchState
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.MAX_ASSET_BYTES
import com.naituw.humaninloop.protocol.MAX_REPLY_ATTACHMENTS
import com.naituw.humaninloop.protocol.UploadScope
import com.naituw.humaninloop.protocol.randomMsgId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlin.math.roundToInt

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AgentDetailScreen(
    controller: AppController,
    state: EngineState,
    agentKey: AgentKey,
    onBack: () -> Unit,
    onOpenRequest: (RequestKey) -> Unit,
    onEditSessionMark: (macId: String, agentKey: String, currentTitle: String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val mac = state.macs[agentKey.macId]
    val agent = state.agents[agentKey.macId]?.get(agentKey.agentKey)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    // A reconnect clears the agent list until the Mac sends a fresh snapshot.
    val sessions = key(backend) { rememberSaveableStateHolder() }
    val canWatch = state.foreground && mac?.online == true && mac.caps.watch && !mac.syncDeferred && agent != null
    var watchError by remember(agentKey) { mutableStateOf<Int?>(null) }
    var actionError by remember(agentKey) { mutableStateOf<Int?>(null) }

    LaunchedEffect(agentKey, backend, lifecycle, canWatch) {
        if (!canWatch) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            watchError = null
            agentAction({ watchError = it }) {
                try {
                    backend.openWatch(agentKey.macId, agentKey.agentKey)
                    awaitCancellation()
                } finally {
                    // Disposal and backgrounding cancel the effect, including its coroutine.
                    withContext(NonCancellable) {
                        backend.closeWatch(agentKey.macId, agentKey.agentKey)
                    }
                }
            }
        }
    }

    Column(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding()) {
        CalmTopBar(
            title = {
                Text(
                    agent?.title?.ifBlank { agent.spawnLabel ?: agent.kindLabel } ?: stringResource(R.string.agent_detail_title),
                    style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            },
            navigationIcon = {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
            },
        )
        if (mac == null || agent == null) {
            Text(
                stringResource(if (mac != null && mac.macId !in state.agents) R.string.agent_detail_waiting_list
                    else R.string.agent_detail_gone),
                Modifier.navigationBarsPadding().padding(16.dp),
            )
            return@Column
        }
        val watch = state.watches[agentKey]
        val frame = watch?.frame?.frame as? JsonObject
        val info = remember(state.inbox, mac.macId, agent.key) {
            state.inbox.firstOrNull { it.macId == mac.macId && it.view?.agentKey == agent.key }?.view?.sessionInfo
        }
        val speedFast = stringResource(R.string.history_speed_fast)
        val speedStandard = stringResource(R.string.history_speed_standard)
        val maxModeLabel = stringResource(R.string.session_info_max_mode)
        val model = remember(frame, info, speedFast, speedStandard, maxModeLabel) {
            listOfNotNull(
                frame.field("model") ?: info?.model,
                frame.field("reasoning") ?: info?.reasoning,
                when (val speed = frame.field("speed") ?: info?.speed?.name?.lowercase()) {
                    "fast" -> speedFast
                    "standard" -> speedStandard
                    else -> speed
                },
                if (info?.maxMode == true) maxModeLabel else null,
            ).joinToString(" · ")
        }
        val baseElapsed = frame.field("activeElapsedSecs")?.toULongOrNull() ?: agent.activeElapsedSecs
        val ticking = agent.state == "working" && mac.online && state.foreground && (!canWatch || watch?.active == true)
        var displayedElapsed by remember(agentKey) { mutableStateOf(baseElapsed) }
        LaunchedEffect(baseElapsed) { displayedElapsed = baseElapsed }
        LaunchedEffect(agentKey, ticking) {
            while (ticking) {
                delay(1_000)
                displayedElapsed += 1uL
            }
        }
        val followed = state.isFollowing(agentKey, agent)
        val edit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf { it.isNotBlank() }) }

        sessions.SaveableStateProvider("${agentKey.macId}|${agentKey.agentKey}") {
            Column(
                Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                GroupedListCard {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(
                            Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.inbox_edit_mark), onClick = edit)
                                .heightIn(min = 48.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            AgentIdentity(mac, agent, false, Modifier.weight(1f))
                            Icon(Icons.Rounded.ChevronRight, null, Modifier.size(20.dp), MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            val waitLabel = agent.backgroundWaitLabel
                            val statusText = when {
                                waitLabel != null -> stringResource(waitLabel)
                                agent.isWaitingSupervisor -> stringResource(R.string.agents_badge_waiting_supervisor)
                                else -> phaseLabel(agent.state)
                            }
                            val statusColor = when {
                                waitLabel != null -> MaterialTheme.colorScheme.primary
                                agent.isWaitingSupervisor -> MaterialTheme.colorScheme.tertiary
                                else -> phaseColor(agent.state)
                            }
                            Text(
                                statusText,
                                color = statusColor,
                                style = MaterialTheme.typography.labelLarge,
                            )
                            Row(Modifier.align(Alignment.CenterVertically), verticalAlignment = Alignment.CenterVertically) {
                                Icon(Icons.Outlined.Schedule, null, Modifier.size(16.dp))
                                Spacer(Modifier.width(4.dp))
                                Text(DateUtils.formatElapsedTime(displayedElapsed.toLong()), style = MaterialTheme.typography.labelLarge)
                            }
                            Row(Modifier.align(Alignment.CenterVertically), verticalAlignment = Alignment.CenterVertically) {
                                Icon(Icons.Rounded.Terminal, null, Modifier.size(16.dp))
                                Spacer(Modifier.width(4.dp))
                                Text(agent.turnSteps.toString(), style = MaterialTheme.typography.labelLarge)
                            }
                        }
                        if (model.isNotBlank()) {
                            Text(model, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        AgentBadges(agent)
                        RequestChip(mac.macId, agent, onOpenRequest)
                    }
                    GroupedListDivider()
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                            value = followed, enabled = mac.online, role = Role.Switch,
                            onValueChange = { on ->
                                scope.launch {
                                    actionError = null
                                    agentAction({ actionError = it }) { backend.setFollow(mac.macId, agent.key, on) }
                                }
                            },
                        ).padding(horizontal = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Outlined.Notifications, null, Modifier.size(20.dp))
                        Text(stringResource(R.string.agent_detail_follow_completion), Modifier.weight(1f))
                        Switch(checked = followed, enabled = mac.online, onCheckedChange = null)
                    }
                    if (mac.caps.away) {
                        GroupedListDivider()
                        SessionAway(mac, agent) { mode ->
                            scope.launch {
                                actionError = null
                                agentAction({ actionError = it }) { backend.setSessionAway(mac.macId, agent.key, mode) }
                            }
                        }
                    }
                    actionError?.let { Text(stringResource(it), Modifier.padding(14.dp), color = MaterialTheme.colorScheme.error) }
                }
                LiveWatchPanel(watch, frame, agent, when {
                    !mac.online -> stringResource(R.string.mac_offline_banner)
                    !mac.caps.watch -> stringResource(R.string.agent_detail_watch_update_mac)
                    !canWatch -> stringResource(R.string.agent_detail_watch_paused)
                    else -> watchError?.let { stringResource(it) } ?: watchClosedNotice(watch?.reason)
                })
            }
            InterjectBar(controller, state, mac, agent, agentKey)
        }
    }
}

@Composable
private fun watchClosedNotice(reason: String?): String? = when (reason) {
    null -> null
    "ended" -> stringResource(R.string.agent_detail_watch_ended)
    "limit" -> stringResource(R.string.agent_detail_watch_limit)
    "notFound" -> stringResource(R.string.agent_detail_gone)
    else -> reason
}

@Composable
private fun SessionAway(mac: MacRuntimeState, agent: AgentView, onSelect: (String) -> Unit) {
    val away = mac.away?.global != null
    val modes = mapOf(
        "follow" to R.string.agent_detail_mode_follow,
        if (away) "normal" to R.string.agent_detail_mode_normal else "away" to R.string.agent_detail_mode_away,
        "mute" to R.string.agent_detail_mode_mute,
    )
    val current = mac.away?.sessions?.firstOrNull { it.sessionId == agent.sessionId }?.mode
        ?.takeIf { it in modes } ?: "follow"
    var expanded by remember(mac.online) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(Icons.Outlined.Tune, null, Modifier.size(20.dp))
        Text(stringResource(R.string.agent_detail_askhuman_mode), Modifier.weight(1f))
        Box {
            TextButton(
                enabled = mac.online,
                onClick = { expanded = true },
                contentPadding = PaddingValues(start = 8.dp, end = 4.dp),
            ) {
                Text(stringResource(modes[current] ?: R.string.agent_detail_mode_follow))
                Icon(Icons.Outlined.ArrowDropDown, null)
            }
            DropdownMenu(expanded, { expanded = false }) {
                modes.forEach { (id, label) ->
                    DropdownMenuItem(
                        text = { Text(stringResource(label)) },
                        modifier = Modifier.semantics { selected = id == current },
                        trailingIcon = { if (id == current) Icon(Icons.Outlined.Check, null) },
                        onClick = { expanded = false; onSelect(id) },
                    )
                }
            }
        }
    }
    if (mac.away?.muteAll == true) Text(
        stringResource(if (current == "mute") R.string.mode_session_off else R.string.mode_session_paused),
        modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

private fun JsonObject?.field(key: String) = (this?.get(key) as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
private fun JsonObject?.objects(key: String) = (this?.get(key) as? JsonArray).orEmpty().filterIsInstance<JsonObject>()

@Composable
private fun LiveWatchPanel(watch: WatchState?, frame: JsonObject?, agent: AgentView, notice: String?) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val latest = frame?.get("latestText") as? JsonObject
    val text = latest.field("text") ?: frame.field("text")
    val steps = remember(frame) { frame.objects("steps") }
    val todos = remember(frame) { frame.objects("todos") }
    val transitionRunning = LocalPushTransitionRunning.current
    GroupedListCard(if (transitionRunning) Modifier else Modifier.animateContentSize()) {
        val action = stringResource(if (expanded) R.string.action_collapse else R.string.action_expand)
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                .clickable(enabled = frame != null, onClickLabel = action) { expanded = !expanded }
                .padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            WatchStatusDot(agent.effectivePhase, active = watch?.active == true && notice == null)
            Text(stringResource(R.string.agent_detail_live_watch), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            if (frame != null) Icon(
                if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                action, tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Column(Modifier.padding(start = 14.dp, end = 14.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            when {
                notice != null -> Text(notice, color = MaterialTheme.colorScheme.onSurfaceVariant)
                watch?.active != true -> Text(stringResource(R.string.status_connecting))
                frame == null -> Text(stringResource(R.string.request_waiting_mac))
            }
            if (text != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Rounded.Terminal, null, Modifier.size(16.dp), MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(
                        if (latest.field("kind") == "thinking") stringResource(R.string.agents_phase_working) else agent.kindLabel,
                        style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                SelectionContainer {
                    Text(
                        text, style = MaterialTheme.typography.bodyMedium, fontFamily = FontFamily.Monospace,
                        maxLines = if (expanded) Int.MAX_VALUE else 5, overflow = TextOverflow.Ellipsis,
                    )
                }
                if (latest.field("truncated") == "true") {
                    Text("…", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            val tool = agent.currentTool
            if (tool != null && tool.isNotBlank() && (text == null || !text.trim().equals(tool.trim(), ignoreCase = true))) {
                AgentPill(Icons.Rounded.Terminal, tool, MaterialTheme.colorScheme.primary)
            }
            if (steps.isNotEmpty()) {
                val omitted = (frame.field("stepsOmitted")?.toIntOrNull() ?: 0) + if (expanded) 0 else (steps.size - 3).coerceAtLeast(0)
                if (omitted > 0) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(Icons.Rounded.Terminal, null, Modifier.size(18.dp))
                        Text("… +$omitted", style = MaterialTheme.typography.bodySmall)
                    }
                }
                for (step in if (expanded) steps else steps.takeLast(3)) {
                    val name = step.field("name") ?: step.field("kind")?.replaceFirstChar { it.uppercase() } ?: agent.kindLabel
                    WatchRow(step.field("state") ?: "done", listOfNotNull(name, step.field("object")).joinToString(" · "), expanded)
                }
            }
            if (todos.isNotEmpty()) {
                val done = todos.count { it.field("state") == "completed" }
                Text("${stringResource(R.string.tab_todos)} · $done/${todos.size}", style = MaterialTheme.typography.titleSmall)
                for (todo in if (expanded) todos else todos.take(3)) {
                    WatchRow(todo.field("state") ?: "pending", todo.field("content") ?: continue, expanded)
                }
                if (!expanded && todos.size > 3) Text("+${todos.size - 3}", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun WatchStatusDot(phase: String, active: Boolean) {
    val pulse = if (active && phase == "working" && !AskHumanMotion.reduceMotion()) {
        rememberInfiniteTransition(label = "watch").animateFloat(
            initialValue = 1f, targetValue = 0.4f,
            animationSpec = infiniteRepeatable(tween(950), RepeatMode.Reverse),
            label = "watchDot",
        )
    } else null
    val tint = if (active) phaseColor(phase) else MaterialTheme.colorScheme.onSurfaceVariant
    Box(Modifier.size(8.dp).graphicsLayer { alpha = pulse?.value ?: 1f }.background(tint, CircleShape))
}

@Composable
private fun WatchRow(status: String, label: String, expanded: Boolean) {
    val icon = when (status) {
        "done", "completed" -> Icons.Outlined.CheckCircle
        "failed" -> Icons.Outlined.ErrorOutline
        "inProgress", "running" -> Icons.Outlined.PlayArrow
        else -> Icons.Outlined.RadioButtonUnchecked
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        val description = when (status) {
            "done", "completed" -> R.string.action_done
            "failed" -> R.string.error_action_failed
            "inProgress", "running" -> R.string.agents_phase_working
            else -> R.string.agents_phase_waiting
        }
        Icon(icon, stringResource(description), Modifier.padding(top = 2.dp).size(18.dp), when (status) {
            "failed" -> MaterialTheme.colorScheme.error
            "inProgress", "running" -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        })
        Text(label, style = MaterialTheme.typography.bodyMedium, maxLines = if (expanded) Int.MAX_VALUE else 2,
            overflow = TextOverflow.Ellipsis)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InterjectBar(
    controller: AppController,
    state: EngineState,
    mac: MacRuntimeState,
    agent: AgentView,
    key: AgentKey,
) {
    val backend = controller.backend
    val context = LocalContext.current
    val focusManager = LocalFocusManager.current
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val draft = remember(backend, key) { AgentComposerDraftStore.get(controller, key) }
    var working by remember { mutableStateOf(false) }
    var uploadJob by remember { mutableStateOf<Job?>(null) }
    var progress by remember { mutableStateOf<String?>(null) }
    var showReview by remember { mutableStateOf(false) }
    val queued = state.interjects[key]
    val pending = queued?.pending ?: agent.pendingInterject
    val editable = queued?.editable ?: if (queued?.clientMsgId != null && queued.pending != agent.pendingInterject) {
        queued.pending
    } else agent.editableInterject ?: pending
    val enabled = mac.caps.interject && mac.online && state.foreground && !mac.syncDeferred
    val busy = working || draft.pendingId != null || draft.review || draft.recalling || draft.withdrawing
    val trimmed = draft.text.trim()
    val count = trimmed.codePointCount(0, trimmed.length)
    val overLimit = count > 20_000

    LaunchedEffect(draft, haptics) {
        snapshotFlow { draft.lastSuccessId }.drop(1).collect {
            haptics.performHapticFeedback(HapticFeedbackType.Confirm)
        }
    }
    LaunchedEffect(draft, draft.pendingId) {
        if (draft.pendingId == null) return@LaunchedEffect
        // A missing acknowledgement is not evidence that the original send failed.
        delay(20_000)
        draft.review = true
    }
    LaunchedEffect(draft.review) { showReview = draft.review }

    fun send() {
        focusManager.clearFocus()
        working = true
        draft.error = null
        draft.delivery = null
        uploadJob = scope.launch {
            try {
                agentAction({ draft.error = it; draft.pendingId = null; draft.releaseUploads() }) {
                    draft.uploadIds = stageFiles(context, backend, mac.macId, UploadScope(agentKey = agent.key), draft.files) {
                        progress = it
                    }
                    progress = null
                    val id = randomMsgId()
                    draft.pendingId = id
                    backend.sendInterject(mac.macId, agent.key, trimmed, draft.uploadIds, clientMsgId = id)
                }
            } finally {
                progress = null
                working = false
            }
        }
    }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier
            .fillMaxWidth()
            // Leave room for Live Watch even with a large draft, attachments and the keyboard open,
            // without introducing BoxWithConstraints subcomposition on Frame 0.
            .layout { measurable, constraints ->
                val maxH = if (constraints.hasBoundedHeight) (constraints.maxHeight * 0.6f).roundToInt() else constraints.maxHeight
                val placeable = measurable.measure(constraints.copy(maxHeight = maxH))
                layout(placeable.width, placeable.height) { placeable.placeRelative(0, 0) }
            },
    ) {
        Column(Modifier.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))) {
            SoftDivider()
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState(), reverseScrolling = true)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val notice = when {
                    draft.pendingId != null || draft.withdrawing || draft.recalling -> R.string.request_waiting_mac
                    else -> draft.delivery
                }
                if (notice != null) {
                    Text(
                        stringResource(notice), Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (mac.caps.interject && (pending > 0uL || draft.recallId != null)) {
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        Text(stringResource(R.string.macs_pending_count, pending.toLong()), Modifier.align(Alignment.CenterVertically),
                            style = MaterialTheme.typography.labelMedium)
                        TextButton(
                            enabled = enabled && !busy && (editable > 0uL || draft.recallId != null),
                            onClick = draft::recall,
                        ) {
                            Icon(Icons.AutoMirrored.Rounded.Undo, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(4.dp))
                            Text(stringResource(if (draft.recallId == null) R.string.action_revert else R.string.action_retry))
                        }
                        TextButton(enabled = enabled && !busy && editable > 0uL && draft.recallId == null, onClick = draft::withdraw) {
                            Text(stringResource(R.string.agent_detail_withdraw))
                        }
                    }
                }
                val blockedStatus = when {
                    !mac.caps.interject -> R.string.agent_detail_cannot_receive
                    !agent.canInterject.ok -> messageProblem(agent.canInterject.reason)
                    !mac.online -> R.string.mac_offline_banner
                    mac.syncDeferred -> R.string.status_syncing
                    else -> null
                }
                if (blockedStatus != null) {
                    Text(
                        stringResource(blockedStatus),
                        Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                progress?.let { UploadProgress(it) { uploadJob?.cancel() } }
                draft.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                if (draft.review) {
                    FilledTonalButton(onClick = { showReview = true }) {
                        Icon(Icons.Outlined.ErrorOutline, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(stringResource(R.string.action_confirm))
                    }
                }
                if (overLimit) Text("$count / 20000", color = MaterialTheme.colorScheme.error)
                if (mac.caps.interject && (agent.canInterject.ok || draft.text.isNotEmpty() || draft.files.isNotEmpty())) {
                    AttachmentPicker(draft.files, !busy, composer = {
                        TonalTextField(
                            value = draft.text, onValueChange = { draft.text = it }, enabled = !busy,
                            modifier = Modifier.weight(1f).padding(horizontal = 4.dp),
                            shape = RoundedCornerShape(28.dp),
                            placeholder = stringResource(R.string.agent_detail_message_placeholder),
                            maxLines = 4, isError = overLimit,
                        )
                        FilledIconButton(
                            onClick = ::send,
                            modifier = Modifier.align(Alignment.Bottom).padding(bottom = 4.dp).size(48.dp),
                            enabled = enabled && agent.canInterject.ok && !busy && draft.recallId == null && !overLimit &&
                                (trimmed.isNotEmpty() || draft.files.isNotEmpty()),
                        ) {
                            Icon(Icons.Rounded.ArrowUpward, stringResource(R.string.action_send), Modifier.size(20.dp))
                        }
                    }) { draft.files = it }
                }
            }
        }
    }
    if (showReview && draft.review) AlertDialog(
        onDismissRequest = { showReview = false },
        icon = { Icon(Icons.Outlined.ErrorOutline, null) },
        title = { Text("${stringResource(R.string.action_received)}?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(listOf(mac.displayName, agent.title.ifBlank { agent.kindLabel }).joinToString(" · "))
                if (draft.text.isNotEmpty()) Text(draft.text, maxLines = 5, overflow = TextOverflow.Ellipsis)
                if (draft.files.isNotEmpty()) Text(stringResource(R.string.request_attach_count, draft.files.size, MAX_REPLY_ATTACHMENTS))
            }
        },
        confirmButton = {
            TextButton(onClick = {
                showReview = false
                draft.review = false
                draft.pendingId = null
                draft.error = null
                draft.releaseUploads()
            }) { Text("${stringResource(R.string.action_revert)} · ${stringResource(R.string.inbox_draft)}") }
        },
        dismissButton = { TextButton(onClick = { showReview = false }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

@Composable
internal fun AttachmentPicker(
    files: List<Uri>,
    enabled: Boolean,
    composer: (@Composable RowScope.() -> Unit)? = null,
    onChange: (ArrayList<Uri>) -> Unit,
) {
    val context = LocalContext.current
    var error by remember { mutableStateOf<String?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { picked ->
        val result = (files + picked).distinct()
        if (result.size > MAX_REPLY_ATTACHMENTS) {
            error = context.getString(R.string.request_attach_count, result.size, MAX_REPLY_ATTACHMENTS)
        } else {
            error = null
            onChange(ArrayList(result))
        }
    }
    files.forEach { uri ->
        val name by produceState(uri.lastPathSegment ?: stringResource(R.string.attachment_original), uri) {
            agentAction({ error = context.getString(it) }) {
                withContext(Dispatchers.IO) {
                    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                        if (it.moveToFirst()) it.getString(0) else null
                    }
                }?.let { value = it }
            }
        }
        Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surfaceContainerLow) {
            Row(
                Modifier.fillMaxWidth().padding(start = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.AutoMirrored.Rounded.InsertDriveFile, null, Modifier.size(18.dp), MaterialTheme.colorScheme.primary)
                Text(name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                IconButton(enabled = enabled, onClick = { onChange(ArrayList(files - uri)); error = null }) {
                    Icon(Icons.Outlined.Close, "${stringResource(R.string.action_delete)} · $name")
                }
            }
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        val count = stringResource(R.string.request_attach_count, files.size, MAX_REPLY_ATTACHMENTS)
        val label = "$count · ≤ ${Formatter.formatFileSize(context, MAX_ASSET_BYTES.toLong())}"
        val canPick = enabled && files.size < MAX_REPLY_ATTACHMENTS
        val pick = { picker.launch(arrayOf("*/*")) }
        if (composer != null) {
            IconButton(
                enabled = canPick,
                onClick = pick,
                modifier = Modifier.align(Alignment.Bottom).padding(bottom = 4.dp).size(48.dp),
            ) {
                Icon(Icons.Outlined.AttachFile, label)
            }
            composer()
        } else {
            FilledTonalButton(enabled = canPick, onClick = pick) {
                Icon(Icons.Outlined.AttachFile, null, Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text(label)
            }
        }
    }
    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
}

@Composable
internal fun UploadProgress(label: String, onCancel: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        Text(label, Modifier.weight(1f))
        TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel)) }
    }
}

/** Stage one file at a time. The returned ID alone does not mean the Mac has received it. */
internal suspend fun stageFiles(
    context: Context,
    backend: RemoteBackend,
    macId: String,
    target: UploadScope,
    files: List<Uri>,
    onProgress: (String) -> Unit,
): ArrayList<String> {
    val media = MediaHelper(context)
    val ids = arrayListOf<String>()
    try {
        for ((index, uri) in files.withIndex()) {
            onProgress(context.getString(R.string.request_attach_count, index + 1, files.size))
            val asset = media.load(uri)
            val id = backend.stageUpload(macId, asset.name, asset.mime, asset.bytes, target)
            ids.add(id)
            val result = backend.state.first { state ->
                val upload = state.uploads[id]
                upload == null || upload.complete || upload.status == "error"
            }.uploads[id]
            check(result?.complete == true) { result?.reason ?: context.getString(R.string.error_action_failed) }
        }
        return ids
    } catch (failure: Exception) {
        withContext(NonCancellable) { ids.forEach { backend.cancelUpload(macId, it) } }
        throw failure
    }
}
