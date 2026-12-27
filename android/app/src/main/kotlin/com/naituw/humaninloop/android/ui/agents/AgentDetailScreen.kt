package com.naituw.humaninloop.android.ui.agents

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.InsertDriveFile
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.platform.MediaHelper
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.engine.WatchState
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.MAX_REPLY_ATTACHMENTS
import com.naituw.humaninloop.protocol.UploadScope
import com.naituw.humaninloop.protocol.randomMsgId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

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
    var watchError by remember(agentKey) { mutableStateOf<String?>(null) }
    var actionError by remember(agentKey) { mutableStateOf<String?>(null) }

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

    Column(modifier.fillMaxSize().imePadding()) {
        Surface(Modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainerLow) {
            Row(
                Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Outlined.ArrowBack, "Back") }
                Text("Session", style = MaterialTheme.typography.titleLarge)
            }
        }
        if (mac == null || agent == null) {
            Text(
                if (mac != null && mac.macId !in state.agents) "Waiting for the Mac’s session list…"
                else "This session is no longer listed on the Mac.",
                Modifier.padding(16.dp),
            )
            return@Column
        }
        val watch = state.watches[agentKey]
        val frame = watch?.frame?.frame as? JsonObject
        val info = state.inbox.firstOrNull { it.macId == mac.macId && it.view?.agentKey == agent.key }?.view?.sessionInfo
        val model = listOfNotNull(
            frame.field("model") ?: info?.model,
            frame.field("reasoning") ?: info?.reasoning,
            frame.field("speed") ?: info?.speed?.name?.lowercase(),
            if (info?.maxMode == true) "Max" else null,
        ).joinToString(" · ")
        val elapsed = frame.field("activeElapsedSecs")?.toULongOrNull() ?: agent.activeElapsedSecs
        val followed = state.isFollowing(agentKey, agent)
        val edit = { onEditSessionMark(mac.macId, agent.key, agent.title.takeIf { it.isNotBlank() }) }

        sessions.SaveableStateProvider("${agentKey.macId}|${agentKey.agentKey}") {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                TonalSectionCard {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        AgentIdentity(mac, agent, false, Modifier.weight(1f).clickable(onClick = edit))
                        FilledTonalIconButton(onClick = edit) { Icon(Icons.Outlined.Edit, "Edit session mark and title") }
                    }
                    val phase = agent.state.replaceFirstChar { it.uppercase() }
                    Text("$phase · ${elapsed.durationLabel()} active · ${agent.turnSteps} steps",
                        color = phaseColor(agent.state), style = MaterialTheme.typography.labelLarge)
                    if (model.isNotBlank()) {
                        Text(model, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    AgentBadges(agent)
                    RequestChip(mac.macId, agent, onOpenRequest)
                    SoftDivider()
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.Outlined.Notifications, null, Modifier.size(20.dp))
                        Text("Follow completion", Modifier.weight(1f))
                        Switch(checked = followed, enabled = mac.online, onCheckedChange = { on ->
                            scope.launch {
                                actionError = null
                                agentAction({ actionError = it }) { backend.setFollow(mac.macId, agent.key, on) }
                            }
                        })
                    }
                    if (mac.caps.away) SessionAway(mac, agent) { mode ->
                        scope.launch {
                            actionError = null
                            agentAction({ actionError = it }) { backend.setSessionAway(mac.macId, agent.key, mode) }
                        }
                    }
                    actionError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                }
                LiveWatchPanel(watch, frame, agent, when {
                    !mac.online -> "Mac offline"
                    !mac.caps.watch -> "Live Watch requires a newer Mac app."
                    !canWatch -> "Watch paused"
                    else -> watchError ?: watch?.reason
                })
                SteerComposer(backend, state, mac, agent, agentKey)
            }
        }
    }
}

private fun ULong.durationLabel(): String = when {
    this >= 3600uL -> "${this / 3600uL}h ${this / 60uL % 60uL}m"
    this >= 60uL -> "${this / 60uL}m ${this % 60uL}s"
    else -> "${this}s"
}

@Composable
private fun SessionAway(mac: MacRuntimeState, agent: AgentView, onSelect: (String) -> Unit) {
    val modes = mapOf("follow" to "Follow Mac", "away" to "Away", "normal" to "Normal", "mute" to "Mute")
    val current = mac.away?.sessions?.firstOrNull { it.sessionId == agent.sessionId }?.mode ?: "follow"
    var expanded by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("AskHuman for this session", Modifier.weight(1f))
        Box {
            FilledTonalButton(
                enabled = mac.online,
                onClick = { expanded = true },
                contentPadding = PaddingValues(start = 14.dp, end = 8.dp),
            ) {
                Text(modes[current] ?: current)
                Icon(Icons.Outlined.ArrowDropDown, null)
            }
            DropdownMenu(expanded, { expanded = false }) {
                modes.forEach { (id, label) ->
                    DropdownMenuItem(
                        text = { Text(label) },
                        trailingIcon = { if (id == current) Icon(Icons.Outlined.Check, "Selected") },
                        onClick = { expanded = false; onSelect(id) },
                    )
                }
            }
        }
    }
}

private fun JsonObject?.field(key: String) = (this?.get(key) as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
private fun JsonObject?.objects(key: String) = (this?.get(key) as? JsonArray).orEmpty().filterIsInstance<JsonObject>()

@Composable
private fun LiveWatchPanel(watch: WatchState?, frame: JsonObject?, agent: AgentView, notice: String?) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val latest = frame?.get("latestText") as? JsonObject
    val text = latest.field("text") ?: frame.field("text")
    val steps = frame.objects("steps")
    val todos = frame.objects("todos")
    TonalSectionCard(
        title = "Live Watch",
        trailing = {
            if (frame != null) {
                TonalPillChip(
                    selected = expanded,
                    onClick = { expanded = !expanded },
                    label = if (expanded) "Collapse" else "Expand",
                    leadingIcon = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                )
            }
        },
    ) {
        when {
            notice != null -> Text(notice, color = MaterialTheme.colorScheme.onSurfaceVariant)
            watch?.active != true -> Text("Connecting to Mac…")
            frame == null -> Text("Waiting for live output…")
        }
        if (text != null) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(Icons.Rounded.Terminal, null, Modifier.size(18.dp), MaterialTheme.colorScheme.primary)
                        Text(
                            if (latest.field("kind") == "thinking") "Thinking" else "Output",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                    SelectionContainer {
                        Text(
                            text,
                            style = MaterialTheme.typography.bodyMedium,
                            fontFamily = FontFamily.Monospace,
                            maxLines = if (expanded) Int.MAX_VALUE else 5,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (latest.field("truncated") == "true") {
                        Text("Excerpt from Mac", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
        agent.currentTool?.let { AgentPill(Icons.Rounded.Terminal, it, MaterialTheme.colorScheme.primary) }
        if (steps.isNotEmpty()) {
            Text("Tool activity", style = MaterialTheme.typography.titleSmall)
            val omitted = (frame.field("stepsOmitted")?.toIntOrNull() ?: 0) + if (expanded) 0 else (steps.size - 3).coerceAtLeast(0)
            if (omitted > 0) Text("$omitted earlier steps", style = MaterialTheme.typography.bodySmall)
            for (step in if (expanded) steps else steps.takeLast(3)) {
                val name = step.field("name") ?: step.field("kind")?.replaceFirstChar { it.uppercase() } ?: "Tool"
                WatchRow(step.field("state") ?: "done", listOfNotNull(name, step.field("object")).joinToString(" · "), expanded)
            }
        }
        if (todos.isNotEmpty()) {
            val done = todos.count { it.field("state") == "completed" }
            Text("Agent TODOs · $done/${todos.size}", style = MaterialTheme.typography.titleSmall)
            for (todo in if (expanded) todos else todos.take(3)) {
                WatchRow(todo.field("state") ?: "pending", todo.field("content") ?: continue, expanded)
            }
            if (!expanded && todos.size > 3) Text("${todos.size - 3} more", style = MaterialTheme.typography.bodySmall)
        }
    }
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
        Icon(icon, status, Modifier.size(18.dp), when (status) {
            "failed" -> MaterialTheme.colorScheme.error
            "inProgress", "running" -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        })
        Text(label, style = MaterialTheme.typography.bodyMedium, maxLines = if (expanded) Int.MAX_VALUE else 2,
            overflow = TextOverflow.Ellipsis)
    }
}

private val uncertainReasons = setOf("desktopUnknown", "controlUnknown", "interrupted", "conflict", "terminalLeftover")

private fun messageProblem(reason: String?): String = when (reason) {
    "idleUnsupported", "notWorking" -> "Continue this session in the original app while the agent is idle."
    "nativeUnavailable", "unsupported" -> "This agent cannot receive messages from the phone."
    "desktopDisconnected" -> "Open the original chat on the Mac to reconnect."
    "desktopSendFailed" -> "The desktop app could not accept the message."
    "terminalUnavailable", "terminalNotReady" -> "The agent’s terminal is unavailable."
    "terminalDraft" -> "The terminal already has an unsent draft."
    "terminalRefusedText" -> "This message cannot be entered in the agent’s terminal."
    "notFound", "ended" -> "This session is no longer available."
    "controlStarting" -> "A message is already waiting for this agent to start."
    "stateChanged", "resultChanged" -> "The session changed. Check its current state before sending."
    "silent" -> "Silent sessions cannot receive queued messages."
    "attachment" -> "An attachment could not be delivered. Remove it and try again."
    null -> "This session cannot receive messages right now."
    else -> "Message unavailable ($reason)."
}

@Composable
private fun SteerComposer(backend: RemoteBackend, state: EngineState, mac: MacRuntimeState, agent: AgentView, key: AgentKey) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var text by rememberSaveable { mutableStateOf("") }
    var files by rememberSaveable { mutableStateOf(arrayListOf<Uri>()) }
    var pendingId by rememberSaveable { mutableStateOf<String?>(null) }
    var uploadIds by rememberSaveable { mutableStateOf(arrayListOf<String>()) }
    var recallId by rememberSaveable { mutableStateOf<String?>(null) }
    var review by rememberSaveable { mutableStateOf(false) }
    var showReview by remember { mutableStateOf(false) }
    var delivery by rememberSaveable { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    var uploadJob by remember { mutableStateOf<Job?>(null) }
    var progress by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val queued = state.interjects[key]
    val pending = queued?.pending ?: agent.pendingInterject
    val editable = queued?.editable ?: if (queued?.clientMsgId != null && queued.pending != agent.pendingInterject) {
        queued.pending
    } else agent.editableInterject ?: pending
    val enabled = mac.caps.interject && mac.online && state.foreground && !mac.syncDeferred
    val busy = working || pendingId != null || review
    val available = enabled && agent.canInterject.ok
    val trimmed = text.trim()
    val overLimit = trimmed.codePointCount(0, trimmed.length) > 20_000

    fun releaseUploads() {
        val ids = uploadIds
        uploadIds = arrayListOf()
        scope.launch { ids.forEach { backend.cancelUpload(mac.macId, it) } }
    }

    LaunchedEffect(backend, key) {
        backend.events.collect { event ->
            if (event !is EngineEvent.InterjectResult || event.macId != key.macId) return@collect
            val ack = event.ack
            if (ack.agentKey != key.agentKey || ack.clientMsgId != pendingId) return@collect
            pendingId = null
            error = null
            delivery = ack.status
            review = ack.reason in uncertainReasons || ack.status == "unknown"
            showReview = review
            when {
                review -> error = "Delivery is uncertain. Check the original chat before sending again."
                ack.status == "rejected" -> error = messageProblem(ack.reason)
                else -> {
                    text = ""
                    files = arrayListOf()
                }
            }
            releaseUploads()
        }
    }
    LaunchedEffect(pendingId) {
        if (pendingId == null) return@LaunchedEffect
        // A missing acknowledgement is not evidence that the original send failed.
        delay(20_000)
        review = true
        showReview = true
    }
    LaunchedEffect(queued, delivery) {
        if (delivery == "queued" && queued == null && backend.state.value.interjects[key] == null) delivery = "read"
    }

    fun send() {
        working = true
        error = null
        delivery = null
        uploadJob = scope.launch {
            try {
                agentAction({ error = it; pendingId = null; releaseUploads() }) {
                    uploadIds = stageFiles(context, backend, mac.macId, UploadScope(agentKey = agent.key), files) { progress = it }
                    progress = null
                    val id = randomMsgId()
                    pendingId = id
                    backend.sendInterject(mac.macId, agent.key, trimmed, uploadIds, clientMsgId = id)
                }
            } finally {
                progress = null
                working = false
            }
        }
    }

    fun recall() {
        working = true
        error = null
        val id = recallId ?: randomMsgId()
        recallId = id
        scope.launch {
            agentAction({ error = it }) {
                // Taking the editable text atomically keeps the agent from reading it while it is being edited.
                val before = backend.state.value.interjects[key]
                backend.queryInterject(mac.macId, agent.key, editable = true, take = true, clientMsgId = id)
                val reply = withTimeoutOrNull(8_000) {
                    backend.state.first { snapshot ->
                        val item = snapshot.interjects[key]
                        item != null && (item.clientMsgId == id || (item != before && item.recalled != null))
                    }.interjects[key]
                }
                if (reply == null) {
                    error = "No reply yet. Retry recall to retrieve the same text."
                } else {
                    recallId = null
                    when {
                        reply.recalled == null -> error = "This Mac could not recall the queued text."
                        reply.recalled == 0uL -> error = "No editable messages remain."
                        else -> {
                            text = listOf(reply.text.orEmpty(), text).filter { it.isNotBlank() }.joinToString("\n\n")
                            delivery = "recalled"
                        }
                    }
                }
            }
            working = false
        }
    }

    TonalSectionCard(title = if (agent.state == "working") "Steer agent" else "Continue session") {
        when {
            review -> AgentPill(Icons.Outlined.ErrorOutline, "Delivery uncertain", MaterialTheme.colorScheme.error)
            pendingId != null -> AgentPill(Icons.Outlined.Schedule, "Sending")
            delivery == "delivered" -> AgentPill(Icons.Outlined.Check, "Delivered")
            delivery == "read" -> AgentPill(Icons.Outlined.DoneAll, "Read")
            delivery == "recalled" -> AgentPill(Icons.AutoMirrored.Outlined.Undo, "Recalled text · Reattach files if needed")
            delivery == "withdrawn" -> AgentPill(Icons.Outlined.Delete, "Withdrawn")
        }
        if (mac.caps.interject && (pending > 0uL || recallId != null)) {
            AgentPill(Icons.Outlined.Schedule, "Queued · $pending")
            Row {
                TextButton(enabled = enabled && !busy && (editable > 0uL || recallId != null), onClick = { recall() }) {
                    Text(if (recallId == null) "Recall and edit" else "Retry recall")
                }
                TextButton(enabled = enabled && !busy && editable > 0uL && recallId == null, onClick = {
                    working = true
                    error = null
                    scope.launch {
                        agentAction({ error = it }) {
                            val old = backend.state.value.interjects[key]
                            backend.clearInterject(mac.macId, agent.key)
                            val result = withTimeoutOrNull(8_000) {
                                backend.state.first { it.interjects[key] != old || it.interjects[key]?.pending == 0uL }
                            }
                            if (result == null) error = "Withdrawal not confirmed."
                            else delivery = "withdrawn"
                        }
                        working = false
                    }
                }) { Text("Withdraw") }
            }
        }
        when {
            !mac.caps.interject -> Text("This Mac does not support steering.")
            !agent.canInterject.ok -> Text(messageProblem(agent.canInterject.reason))
            !enabled -> Text("Reconnect to the Mac to send a message.")
        }
        if (mac.caps.interject && (agent.canInterject.ok || text.isNotEmpty() || files.isNotEmpty())) {
            TonalTextField(
                value = text, onValueChange = { text = it }, enabled = !busy,
                label = "Message", minLines = 2, maxLines = 8, isError = overLimit,
            )
            if (overLimit) Text("Use up to 20,000 characters.", color = MaterialTheme.colorScheme.error)
            AttachmentPicker(files, !busy) { files = it }
        }
        progress?.let { UploadProgress(it) { uploadJob?.cancel() } }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (review) {
            Button(onClick = { showReview = true }) { Text("Review delivery") }
        } else if (mac.caps.interject && agent.canInterject.ok) {
            Button(
                onClick = { send() },
                enabled = available && !busy && recallId == null && !overLimit && (trimmed.isNotEmpty() || files.isNotEmpty()),
                modifier = Modifier.align(Alignment.End),
                shape = CircleShape,
            ) {
                Icon(Icons.AutoMirrored.Rounded.Send, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Send")
            }
        }
    }
    if (showReview) AlertDialog(
        onDismissRequest = { showReview = false },
        title = { Text("Was the message delivered?") },
        text = { Text("Check the original chat and any unsent text in the terminal. Sending again could duplicate the message.") },
        confirmButton = {
            TextButton(onClick = {
                showReview = false
                review = false
                pendingId = null
                error = null
                releaseUploads()
            }) { Text("I have checked the original chat") }
        },
        dismissButton = { TextButton(onClick = { showReview = false }) { Text("Keep waiting") } },
    )
}

@Composable
internal fun AttachmentPicker(files: List<Uri>, enabled: Boolean, onChange: (ArrayList<Uri>) -> Unit) {
    val context = LocalContext.current
    var error by remember { mutableStateOf<String?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { picked ->
        val result = (files + picked).distinct()
        if (result.size > MAX_REPLY_ATTACHMENTS) {
            error = "Choose up to $MAX_REPLY_ATTACHMENTS files in total."
        } else {
            error = null
            onChange(ArrayList(result))
        }
    }
    files.forEach { uri ->
        val name by produceState(uri.lastPathSegment ?: "Attachment", uri) {
            agentAction({ error = it }) {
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
                Icon(Icons.AutoMirrored.Outlined.InsertDriveFile, null, Modifier.size(18.dp), MaterialTheme.colorScheme.primary)
                Text(name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                IconButton(enabled = enabled, onClick = { onChange(ArrayList(files - uri)); error = null }) {
                    Icon(Icons.Outlined.Close, "Remove $name")
                }
            }
        }
    }
    FilledTonalButton(
        enabled = enabled && files.size < MAX_REPLY_ATTACHMENTS,
        onClick = { picker.launch(arrayOf("*/*")) },
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Icon(Icons.Outlined.AttachFile, null, Modifier.size(18.dp))
        Spacer(Modifier.width(6.dp))
        Text("Attach · ${files.size}/$MAX_REPLY_ATTACHMENTS · 10 MiB each")
    }
    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
}

@Composable
internal fun UploadProgress(label: String, onCancel: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        Text(label, Modifier.weight(1f))
        TextButton(onClick = onCancel) { Text("Cancel") }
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
            onProgress("Uploading ${index + 1} of ${files.size}")
            val asset = media.load(uri)
            val id = backend.stageUpload(macId, asset.name, asset.mime, asset.bytes, target)
            ids.add(id)
            val result = backend.state.first { state ->
                val upload = state.uploads[id]
                upload == null || upload.complete || upload.status == "error"
            }.uploads[id]
            check(result?.complete == true) { result?.reason ?: "Could not upload ${asset.name}." }
        }
        return ids
    } catch (failure: Exception) {
        withContext(NonCancellable) { ids.forEach { backend.cancelUpload(macId, it) } }
        throw failure
    }
}
