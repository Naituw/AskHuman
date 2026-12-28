package com.naituw.humaninloop.android.ui.agents

import android.net.Uri
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.BiometricAuthHelper
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalSearchField
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.android.ui.common.markColor
import com.naituw.humaninloop.android.ui.common.markIconResource
import com.naituw.humaninloop.android.ui.marks.markName
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.SessionMarkValidator
import com.naituw.humaninloop.engine.SessionMarkVocab
import com.naituw.humaninloop.protocol.MAX_TASK_SKILLS
import com.naituw.humaninloop.protocol.MarkView
import com.naituw.humaninloop.protocol.SkillOption
import com.naituw.humaninloop.protocol.TaskCreate
import com.naituw.humaninloop.protocol.TaskOptions
import com.naituw.humaninloop.protocol.TaskSpeed
import com.naituw.humaninloop.protocol.TaskStatus
import com.naituw.humaninloop.protocol.UploadScope
import com.naituw.humaninloop.protocol.randomMsgId
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json

private val taskSaver = Saver<TaskCreate?, String>(
    save = { task -> task?.let { Json.encodeToString(TaskCreate.serializer(), it) } },
    restore = { Json.decodeFromString(TaskCreate.serializer(), it) },
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NewTaskSheet(
    controller: AppController,
    state: EngineState,
    launches: AgentLaunches,
    resume: TaskLaunch?,
    onDismiss: () -> Unit,
    onTaskCreated: (AgentKey) -> Unit,
) {
    val backend = controller.backend
    val activity = LocalActivity.current as? FragmentActivity
    val scope = rememberCoroutineScope()
    var macId by rememberSaveable {
        mutableStateOf(resume?.macId ?: state.macs.values.firstOrNull { it.online && it.caps.newTask }?.macId)
    }
    LaunchedEffect(state.macs, macId) {
        if (macId == null) {
            state.macs.values.firstOrNull { it.online && it.caps.newTask }?.let { macId = it.macId }
        }
    }
    var prompt by rememberSaveable(stateSaver = TextFieldValue.Saver) {
        mutableStateOf(TextFieldValue(resume?.task?.text.orEmpty()))
    }
    var confirmDiscard by rememberSaveable { mutableStateOf(false) }
    val mac = state.macs[macId]
    val options = state.taskOptions[macId]
    var prepared by rememberSaveable(stateSaver = taskSaver) { mutableStateOf(resume?.task) }
    var submitting by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf<String?>(null) }
    var launchJob by remember { mutableStateOf<Job?>(null) }
    var error by remember { mutableStateOf<Int?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    val online = mac?.online == true && mac.caps.newTask && !mac.syncDeferred

    LaunchedEffect(backend, macId, online, prepared == null) {
        if (mac != null && online && prepared == null) {
            error = null
            agentAction({ error = it }) { backend.loadTaskOptions(mac.macId) }
        }
    }

    fun launchTask(target: MacRuntimeState, draft: TaskCreate, files: List<Uri>) {
        if (submitting) return
        error = null
        submitting = true
        launchJob = scope.launch {
            try {
                agentAction({ error = it }) {
                    checkNotNull(activity)
                    val confirmed = BiometricAuthHelper.authenticate(
                        activity,
                        listOf(activity.getString(R.string.new_task_biometric_title), draft.agentKind, target.displayName)
                            .joinToString(" · "),
                    )
                    if (!confirmed) {
                        error = R.string.history_outcome_cancelled
                        return@agentAction
                    }
                    // Freeze the whole request, including its upload IDs, before the first possible send.
                    val task = prepared ?: run {
                        val ids = stageFiles(activity, backend, target.macId, UploadScope(taskId = draft.clientMsgId), files) {
                            progress = it
                        }
                        draft.copy(files = ids.takeIf { it.isNotEmpty() })
                    }
                    progress = null
                    if (prepared == null) launches.track(TaskLaunch(target.macId, task, files))
                    prepared = task
                    attempt++
                    backend.createTask(target.macId, task)
                }
            } finally {
                progress = null
                submitting = false
            }
        }
    }

    fun canDismiss(): Boolean {
        if (submitting) return false
        if (prepared != null || prompt.text.isBlank()) return true
        confirmDiscard = true
        return false
    }

    fun requestDismiss() {
        if (canDismiss()) onDismiss()
    }

    ModalBottomSheet(
        modifier = Modifier.statusBarsPadding(),
        onDismissRequest = ::requestDismiss,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { it != SheetValue.Hidden || canDismiss() },
        ),
    ) {
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding()
                .padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.new_task_title), Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
                FilledTonalIconButton(enabled = !submitting, onClick = ::requestDismiss) {
                    Icon(Icons.Outlined.Close, stringResource(R.string.action_close))
                }
            }
            val form = rememberSaveableStateHolder()
            val task = prepared
            when {
                task != null -> TaskProgress(
                    task, state.tasks[task.clientMsgId], attempt, online, submitting, error,
                    listed = state.tasks[task.clientMsgId]?.isListed(state, macId) == true,
                    reopened = resume?.task?.clientMsgId == task.clientMsgId && attempt == 0,
                    onRetry = { if (mac != null) launchTask(mac, task, emptyList()) },
                    onEdit = { launches.dismiss(task.clientMsgId); error = null; prepared = null },
                    onCreated = { key -> macId?.let { onTaskCreated(AgentKey(it, key)) } },
                    onDismiss = onDismiss,
                )
                submitting -> {
                    val uploading = progress
                    if (uploading != null) UploadProgress(uploading) { launchJob?.cancel() }
                    else Text(stringResource(R.string.new_task_biometric_subtitle))
                }
                else -> form.SaveableStateProvider("draft") {
                    Column(
                        Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        TonalSectionCard(contentPadding = 16.dp) {
                            PickerRow(
                                stringResource(R.string.new_task_mac), mac?.displayName ?: stringResource(R.string.todos_choose_mac),
                                choices = state.macs.values.map { target ->
                                    val status = stringResource(when {
                                        !target.online -> R.string.status_offline
                                        !target.caps.newTask -> R.string.status_connection_blocked
                                        else -> R.string.status_online
                                    })
                                    Choice(target.macId, target.displayName, status, enabled = target.online && target.caps.newTask) {
                                        Icon(deviceIconVector(target.icon), null, Modifier.size(32.dp), MaterialTheme.colorScheme.primary)
                                    }
                                },
                                selectedId = mac?.macId,
                            ) { macId = it }
                            when {
                                mac == null -> Text(
                                    stringResource(if (state.macs.isEmpty()) R.string.macs_empty_body else R.string.mac_offline_banner),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                !mac.online -> Text(stringResource(R.string.mac_offline_banner),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                mac.syncDeferred -> Text(stringResource(R.string.status_syncing),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                !mac.caps.newTask -> Text(stringResource(R.string.status_connection_blocked),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                options == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                                !options.enabled -> Text(options.blocked ?: stringResource(R.string.status_connection_blocked),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            var optionsTimedOut by remember(macId, online, options == null) { mutableStateOf(false) }
                            LaunchedEffect(macId, online, options == null) {
                                if (online && options == null) {
                                    delay(4_000)
                                    optionsTimedOut = true
                                }
                            }
                            if (online && (error != null || options?.enabled == false || (options == null && optionsTimedOut))) {
                                FilledTonalButton(onClick = {
                                    optionsTimedOut = false
                                    scope.launch {
                                        error = null
                                        agentAction({ error = it }) { backend.loadTaskOptions(mac.macId) }
                                    }
                                }) { Text(stringResource(R.string.action_refresh)) }
                            }
                        }
                        if (mac != null && options?.enabled == true) {
                            TaskForm(
                                backend, state, mac, options, online,
                                resume?.takeIf { it.macId == mac.macId }, prompt, { prompt = it },
                            ) { draft, files -> launchTask(mac, draft, files) }
                        }
                        error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                    }
                }
            }
        }
    }
    if (confirmDiscard) AlertDialog(
        onDismissRequest = { confirmDiscard = false },
        title = { Text(stringResource(R.string.mark_discard_title)) },
        text = { Text(prompt.text, maxLines = 4, overflow = TextOverflow.Ellipsis) },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_discard)) } },
        dismissButton = {
            TextButton(onClick = { confirmDiscard = false }) { Text(stringResource(R.string.action_cancel)) }
        },
    )
}

@Composable
private fun TaskProgress(
    task: TaskCreate,
    status: TaskStatus?,
    attempt: Int,
    online: Boolean,
    submitting: Boolean,
    error: Int?,
    listed: Boolean,
    reopened: Boolean,
    onRetry: () -> Unit,
    onEdit: () -> Unit,
    onCreated: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val stage = status?.stage ?: "sending"
    val agentKey = status?.agentKey
    var timedOut by remember(task.clientMsgId, attempt, stage) { mutableStateOf(false) }
    var disconnected by rememberSaveable(task.clientMsgId, attempt) { mutableStateOf(false) }
    LaunchedEffect(online) { if (!online) disconnected = true }
    LaunchedEffect(task.clientMsgId, attempt, stage, agentKey, listed) {
        if (agentKey != null && listed) {
            onCreated(agentKey)
        } else if (stage == "sending") {
            delay(20_000)
            timedOut = true
        }
    }
    val unknown = status?.uncertain == true ||
        (stage in listOf("sending", "accepted", "launching", "launched") && (timedOut || disconnected || error != null))
    val failed = stage == "failed" && !unknown
    val active = !unknown && !failed && stage != "unmatched" && !listed
    TonalSectionCard(modifier = Modifier.verticalScroll(rememberScrollState())) {
        Text(launchStatus(status, unknown), style = MaterialTheme.typography.titleMedium)
        if (active || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            SessionAvatarWithMark(agentKind = task.agentKind, size = 32.dp, showLabel = false)
            Text(listOfNotNull(task.agentKind, task.model, status?.launchTarget).joinToString(" · "))
        }
        if (task.text.isNotEmpty()) Text(task.text, maxLines = 4, overflow = TextOverflow.Ellipsis)
        (error?.let { stringResource(it) } ?: status?.reason)?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        when {
            unknown || (reopened && active && stage in listOf("sending", "accepted", "launching")) -> {
                Button(onClick = onRetry, enabled = online && !submitting, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.action_retry))
                }
            }
            failed -> Button(onClick = onEdit, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Outlined.Edit, null, Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.action_try_again))
            }
        }
        TextButton(enabled = !submitting, onClick = onDismiss) { Text(stringResource(R.string.action_close)) }
    }
}

private val markSaver = Saver<MarkView?, String>(
    save = { mark -> mark?.let { Json.encodeToString(MarkView.serializer(), it) } },
    restore = { Json.decodeFromString(MarkView.serializer(), it) },
)

internal fun fixedTaskPermission(mode: String, selectable: Boolean): String? = when (mode) {
    "ask", "choose", "select" -> if (selectable) null else "default"
    "auto", "yolo" -> "auto"
    "agentDefault", "default" -> "default"
    else -> if (selectable) null else "default"
}

@Composable
private fun TaskForm(
    backend: RemoteBackend,
    state: EngineState,
    mac: MacRuntimeState,
    options: TaskOptions,
    online: Boolean,
    resume: TaskLaunch?,
    prompt: TextFieldValue,
    onPrompt: (TextFieldValue) -> Unit,
    onSubmit: (TaskCreate, List<Uri>) -> Unit,
) {
    val initial = resume?.task
    var workspaceId by rememberSaveable(mac.macId) {
        mutableStateOf(initial?.workspaceId ?: options.workspaces.firstOrNull()?.id)
    }
    var kind by rememberSaveable(mac.macId) { mutableStateOf(initial?.agentKind ?: options.agents.firstOrNull { it.ready }?.kind) }
    val workspace = options.workspaces.firstOrNull { it.id == workspaceId }
    val agent = options.agents.firstOrNull { it.kind == kind && it.ready }
    val initialAgent = initial?.takeIf { it.agentKind == kind }
    var modelId by rememberSaveable(mac.macId, kind) { mutableStateOf(initialAgent?.model.orEmpty()) }
    val models = agent?.models.orEmpty()
    val model = models.firstOrNull { it.id == modelId }
    val defaultModel = agent?.defaultModel.takeIf { model == null }
    val efforts = (model?.efforts ?: defaultModel?.efforts).orEmpty()
    val defaultEffort = model?.defaultEffort ?: defaultModel?.defaultEffort
    val initialModel = initialAgent?.takeIf { it.model.orEmpty() == modelId }
    var effort by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf(initialModel?.effort.orEmpty()) }
    var fast by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf(initialModel?.speed == TaskSpeed.FAST) }
    var allowMax by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf(initialModel?.allowMax == true) }
    val speedControl = agent?.kind == "codex" && agent.speedControl == true
    val fastSupported = speedControl && model?.fastSupported == true
    val maxControl = agent?.kind == "cursor" && agent.maxControl == true
    val maxRequired = maxControl && (model?.maxRequired ?: defaultModel?.maxRequired) == true
    val fixedPolicy = fixedTaskPermission(options.permissionMode, agent?.permissionSelectable == true)
    var choice by rememberSaveable(mac.macId, kind, options.permissionMode, fixedPolicy) {
        mutableStateOf(initialAgent?.let { if (it.permission == "yolo") "auto" else "ask" })
    }
    val permission = fixedPolicy ?: choice
    var mark by rememberSaveable(mac.macId, kind, stateSaver = markSaver) { mutableStateOf(initialAgent?.mark) }
    var todoId by rememberSaveable(mac.macId, workspaceId) {
        mutableStateOf(initial?.takeIf { it.workspaceId == workspaceId }?.todoId.orEmpty())
    }
    var skills by rememberSaveable(mac.macId, workspaceId, kind) {
        mutableStateOf(ArrayList(initialAgent?.takeIf { it.workspaceId == workspaceId }?.skills.orEmpty()))
    }
    var files by rememberSaveable(mac.macId) { mutableStateOf(ArrayList(resume?.files.orEmpty())) }
    var loadError by remember(mac.macId, workspaceId, kind) { mutableStateOf<Int?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    val taskTodos = state.taskTodos[mac.macId]?.takeIf { it.workspaceId == workspace?.id }
    val todo = taskTodos?.todos?.firstOrNull { it.id == todoId }
    val catalog = state.taskSkills[mac.macId]?.takeIf {
        it.workspaceId == workspace?.id && it.agentKind == agent?.kind && mac.caps.taskSkills
    }
    val availableSkills = catalog?.takeIf { it.status == "ok" }?.skills.orEmpty()
    val skillsValid = skills.all { name -> availableSkills.any { it.name == name } }

    LaunchedEffect(backend, mac.macId, workspace?.id, online, reload) {
        if (online && workspace != null) agentAction({ loadError = it }) {
            backend.loadTaskTodos(mac.macId, workspace.id)
        }
    }
    LaunchedEffect(backend, mac.macId, workspace?.id, agent?.kind, mac.caps.taskSkills, online, reload) {
        if (online && mac.caps.taskSkills && workspace != null && agent != null) agentAction({ loadError = it }) {
            backend.loadTaskSkills(mac.macId, workspace.id, agent.kind)
        }
    }

    TonalSectionCard(contentPadding = 16.dp) {
        PickerRow(
            stringResource(R.string.new_task_workspace), workspace?.label ?: stringResource(R.string.action_choose),
            options.workspaces.map { Choice(it.id, it.label, it.subtitle) },
            searchable = true,
            selectedId = workspace?.id,
        ) { workspaceId = it }
        if (options.workspaces.isEmpty()) Text(stringResource(R.string.history_no_matches))
        SoftDivider()
        PickerRow(
            stringResource(R.string.new_task_agent),
            agent?.let { listOf(it.label, it.subtitle).filter(String::isNotBlank).joinToString(" · ") }
                ?: stringResource(R.string.action_choose),
            choices = options.agents.map { option ->
                val readiness = if (option.ready) "" else option.reason ?: stringResource(R.string.status_connection_blocked)
                val detail = listOf(option.subtitle, readiness).filter(String::isNotBlank).joinToString(" · ")
                Choice(option.kind, option.label, detail, enabled = option.ready) {
                    SessionAvatarWithMark(
                        agentKind = option.kind,
                        size = 32.dp,
                        showLabel = false,
                        cutoutColor = MaterialTheme.colorScheme.surfaceContainerLowest,
                    )
                }
            },
            selectedId = agent?.kind,
        ) { kind = it }
        if (agent == null) return@TonalSectionCard
        if (agent.markPreset == true) {
            SoftDivider()
            InitialMarkRow(mark) { mark = it }
        }
        val agentDefault = stringResource(R.string.new_task_agent_default)
        if (models.isNotEmpty()) {
            SoftDivider()
            val defaultLabel = agent.defaultModel?.label?.let { "$agentDefault · $it" } ?: agentDefault
            PickerRow(
                stringResource(R.string.new_task_model), model?.label ?: defaultLabel,
                listOf(Choice("", defaultLabel)) + models.map { Choice(it.id, it.label, it.note.orEmpty()) },
                searchable = true, selectedId = model?.id.orEmpty(),
            ) { modelId = it }
        }
        if (efforts.isNotEmpty()) {
            SoftDivider()
            val defaultLabel = defaultEffort?.let { "$agentDefault · $it" } ?: agentDefault
            PickerRow(
                stringResource(R.string.session_info_reasoning), effort.takeIf { it in efforts } ?: defaultLabel,
                listOf(Choice("", defaultLabel)) + efforts.map { Choice(it, it) },
                selectedId = effort.takeIf { it in efforts }.orEmpty(),
            ) { effort = it }
        }
        if (speedControl) {
            SoftDivider()
            TaskSwitch(
                title = "${stringResource(R.string.session_info_speed)} · ${stringResource(R.string.history_speed_fast)}",
                hint = if (fastSupported) null else stringResource(R.string.new_task_fast_unavailable),
                checked = fast && fastSupported, enabled = fastSupported,
            ) { fast = it }
        }
        if (maxControl) {
            SoftDivider()
            TaskSwitch(
                title = stringResource(R.string.session_info_max_mode),
                hint = if (maxRequired) stringResource(R.string.request_required_suffix).trim(' ', '·') else null,
                checked = allowMax, enabled = true,
            ) { allowMax = it }
        }
    }
    if (agent == null) return

    TonalSectionCard(
        title = stringResource(if (fixedPolicy == null) R.string.new_task_permission_required else R.string.new_task_permission_policy),
        contentPadding = 16.dp,
    ) {
        val ask = stringResource(R.string.new_task_permission_ask)
        val auto = stringResource(R.string.new_task_permission_auto)
        val askHint = stringResource(R.string.new_task_permission_ask_desc)
        val autoHint = stringResource(R.string.new_task_permission_auto_desc)
        if (fixedPolicy == null) {
            Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                PermissionRow(ask, askHint, permission == "ask") { choice = "ask" }
                PermissionRow(auto, autoHint, permission == "auto") { choice = "auto" }
            }
        } else {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Icon(Icons.Outlined.Lock, null, Modifier.size(20.dp))
                Column {
                    val useDefault = fixedPolicy == "default"
                    Text(when {
                        useDefault -> stringResource(R.string.new_task_agent_default)
                        fixedPolicy == "auto" -> auto
                        else -> ask
                    }, style = MaterialTheme.typography.titleSmall)
                    if (!useDefault) Text(
                        if (fixedPolicy == "auto") autoHint else askHint,
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }

    val trimmed = prompt.text.trim()
    val count = trimmed.codePointCount(0, trimmed.length)
    TonalSectionCard(contentPadding = 16.dp) {
        if (workspace != null) {
            PickerRow(
                stringResource(R.string.new_task_existing_todo), todo?.text ?: stringResource(R.string.new_task_none),
                listOf(Choice("", stringResource(R.string.new_task_none))) + taskTodos?.todos.orEmpty().map {
                    Choice(it.id, it.text, if (it.attachments > 0uL) stringResource(R.string.content_file_count, it.attachments.toLong()) else "")
                }, searchable = true, selectedId = todoId,
            ) { todoId = it }
            if (todoId.isNotEmpty() && todo == null) {
                Text(stringResource(R.string.new_task_todo_unavailable), color = MaterialTheme.colorScheme.error)
            }
        }
        val skillReady = workspace != null && mac.caps.taskSkills
        if (skillReady || skills.isNotEmpty()) {
            SkillPicker(availableSkills, skills, catalog?.status) { skills = it }
            if (!skillsValid) Text(stringResource(R.string.new_task_choose_skills), color = MaterialTheme.colorScheme.error)
        }
        loadError?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        val waitingExtras = online && workspace != null && (taskTodos == null || (skillReady && catalog == null))
        var extrasTimedOut by remember(mac.macId, workspace?.id, agent.kind, reload, waitingExtras) { mutableStateOf(false) }
        LaunchedEffect(mac.macId, workspace?.id, agent.kind, reload, waitingExtras) {
            if (waitingExtras) {
                delay(4_000)
                extrasTimedOut = true
            }
        }
        val catalogFailed = skillReady && catalog != null && catalog.status != "ok"
        if (online && workspace != null && (loadError != null || catalogFailed || (waitingExtras && extrasTimedOut))) {
            FilledTonalButton(onClick = { loadError = null; extrasTimedOut = false; reload++ }) {
                Text(stringResource(R.string.action_refresh))
            }
        }
        // Slash suggestions need the cursor position and IME composition from TextFieldValue.
        TextField(
            value = prompt,
            onValueChange = onPrompt,
            label = { Text(stringResource(if (todo != null) R.string.request_additional_details else R.string.new_task_title)) },
            placeholder = { Text(stringResource(R.string.new_task_prompt_placeholder)) },
            supportingText = {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    if (skillReady) Text("/ · ${stringResource(R.string.new_task_choose_skills)}", Modifier.weight(1f))
                    Text("$count / 3000")
                }
            },
            isError = count > 3000,
            shape = RoundedCornerShape(16.dp),
            colors = TextFieldDefaults.colors(
                focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                errorContainerColor = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.45f),
                focusedIndicatorColor = Color.Transparent,
                unfocusedIndicatorColor = Color.Transparent,
                errorIndicatorColor = Color.Transparent,
            ),
            minLines = 4, maxLines = 9, modifier = Modifier.fillMaxWidth(),
        )
        if (skillReady && skills.size < MAX_TASK_SKILLS) {
            SlashSuggestions(prompt, availableSkills, skills) { name, updated ->
                skills = ArrayList(skills + name)
                onPrompt(updated)
            }
        }

        if (options.attachmentsSupported == true || files.isNotEmpty()) {
            AttachmentPicker(files, enabled = true) { files = it }
        }
    }
    val ready = online && workspace != null && permission != null && skillsValid && count <= 3000 &&
        (trimmed.isNotEmpty() || todo != null) && (todoId.isEmpty() || todo != null) &&
        (!maxRequired || allowMax) && (files.isEmpty() || options.attachmentsSupported == true)
    Button(
        enabled = ready,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        shape = CircleShape,
        onClick = {
            val task = TaskCreate(
                clientMsgId = randomMsgId(),
                workspaceId = requireNotNull(workspace).id,
                agentKind = agent.kind,
                // TaskCreate uses the gateway’s wire values for Ask and Auto.
                permission = if (permission == "auto") "yolo" else "default",
                text = trimmed,
                todoId = todo?.id,
                model = model?.id,
                effort = effort.takeIf { it in efforts },
                speed = when {
                    !speedControl -> null
                    fastSupported && fast -> TaskSpeed.FAST
                    else -> TaskSpeed.STANDARD
                },
                allowMax = true.takeIf { maxControl && allowMax },
                mark = mark.takeIf { agent.markPreset == true },
                skills = skills,
            )
            onSubmit(task, files)
        },
    ) {
        Icon(Icons.Outlined.Lock, null, Modifier.size(18.dp))
        Spacer(Modifier.width(6.dp))
        Text(stringResource(R.string.new_task_start))
    }
}

@Composable
private fun TaskSwitch(title: String, hint: String?, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
            value = checked, enabled = enabled, role = Role.Switch, onValueChange = onChange,
        ),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            if (hint != null) Text(hint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

@Composable
private fun PermissionRow(title: String, hint: String, selected: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(selected, role = Role.RadioButton, onClick = onClick),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        RadioButton(selected, onClick = null)
        Column {
            Text(title, style = MaterialTheme.typography.titleSmall)
            Text(hint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private data class Choice(
    val id: String,
    val label: String,
    val detail: String = "",
    val enabled: Boolean = true,
    val leading: (@Composable () -> Unit)? = null,
) {
    fun matches(query: String) = label.contains(query, true) || detail.contains(query, true) || id.contains(query, true)
}

@Composable
private fun PickerRow(
    title: String,
    value: String,
    choices: List<Choice>,
    searchable: Boolean = false,
    selectedId: String?,
    onSelect: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    val focusManager = LocalFocusManager.current
    Row(
        Modifier.fillMaxWidth().clickable(
            enabled = choices.isNotEmpty(), role = Role.Button, onClickLabel = stringResource(R.string.action_choose),
        ) { focusManager.clearFocus(); expanded = true }.heightIn(min = 52.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (selectedId != null) choices.firstOrNull { it.id == selectedId }?.leading?.invoke()
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(value, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Icon(Icons.Rounded.KeyboardArrowDown, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (expanded) {
        ChoiceDialog(title, choices, searchable, selectedId = selectedId, onDismiss = { expanded = false }) {
            onSelect(it)
            expanded = false
        }
    }
}

@Composable
private fun ChoiceDialog(
    title: String,
    choices: List<Choice>,
    searchable: Boolean,
    selectedId: String? = null,
    selected: List<String>? = null,
    onDismiss: () -> Unit,
    onSelect: (String) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val results = choices.filter { it.matches(query.trim()) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
        title = { Text(title) },
        text = {
            val focusManager = LocalFocusManager.current
            val listState = rememberLazyListState()
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (searchable) TonalSearchField(
                    query, { query = it; listState.requestScrollToItem(0) },
                    placeholder = stringResource(R.string.filter_menu), onSearch = { focusManager.clearFocus() },
                )
                if (results.isEmpty()) Text(stringResource(R.string.find_no_matches))
                LazyColumn(
                    Modifier.heightIn(max = 360.dp).then(if (selected == null) Modifier.selectableGroup() else Modifier),
                    state = listState,
                ) {
                    items(results) { choice ->
                        val checked = selected?.contains(choice.id) ?: (choice.id == selectedId)
                        val enabled = choice.enabled && (selected == null || checked || selected.size < MAX_TASK_SKILLS)
                        val selection = if (selected == null) {
                            Modifier.selectable(checked, enabled, Role.RadioButton) { onSelect(choice.id) }
                        } else {
                            Modifier.toggleable(checked, enabled, Role.Checkbox) { onSelect(choice.id) }
                        }
                        Row(
                            Modifier.fillMaxWidth().then(selection).heightIn(min = 52.dp).padding(vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            if (selected != null) Checkbox(checked, onCheckedChange = null, enabled = enabled)
                            else RadioButton(checked, onClick = null, enabled = enabled)
                            choice.leading?.invoke()
                            Column(Modifier.weight(1f)) {
                                Text(choice.label, style = MaterialTheme.typography.titleSmall,
                                    color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
                                if (choice.detail.isNotBlank()) {
                                    Text(choice.detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(if (selected == null) R.string.action_cancel else R.string.action_done))
            }
        },
    )
}

private fun SkillOption.choice() = Choice(
    name, listOfNotNull("/$name", displayName).joinToString(" · "), description.orEmpty(),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SkillPicker(
    options: List<SkillOption>,
    selected: List<String>,
    status: String?,
    onChange: (ArrayList<String>) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    val focusManager = LocalFocusManager.current
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(
            stringResource(R.string.new_task_skills_count, selected.size, MAX_TASK_SKILLS),
            Modifier.align(Alignment.CenterVertically), style = MaterialTheme.typography.titleSmall,
        )
        FilledTonalButton(enabled = options.isNotEmpty(), onClick = { focusManager.clearFocus(); expanded = true }) {
            Text(stringResource(when {
                status == null -> R.string.status_syncing
                status != "ok" -> R.string.error_action_failed
                options.isEmpty() -> R.string.new_task_none
                else -> R.string.new_task_choose_skills
            }))
        }
    }
    if (selected.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        selected.forEach { name ->
            InputChip(
                selected = true, onClick = { onChange(ArrayList(selected - name)) }, shape = CircleShape, border = null,
                label = {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("/$name", Modifier.weight(1f, fill = false), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Icon(Icons.Outlined.Close, "${stringResource(R.string.action_delete)} · $name", Modifier.size(16.dp))
                    }
                },
            )
        }
    }
    if (expanded) ChoiceDialog(
        stringResource(R.string.new_task_skills_count, selected.size, MAX_TASK_SKILLS), options.map { it.choice() }, searchable = true,
        selected = selected, onDismiss = { expanded = false },
    ) { name -> onChange(ArrayList(if (name in selected) selected - name else selected + name)) }
}

@Composable
private fun SlashSuggestions(
    value: TextFieldValue,
    options: List<SkillOption>,
    selected: List<String>,
    onPick: (String, TextFieldValue) -> Unit,
) {
    if (!value.selection.collapsed || value.composition != null) return
    val end = value.selection.start
    val prefix = value.text.substring(0, end)
    val start = prefix.indexOfLast { it.isWhitespace() } + 1
    if (prefix.getOrNull(start) != '/') return
    val query = prefix.substring(start + 1)
    val matches = options.asSequence().filter { it.name !in selected && it.choice().matches(query) }.take(5)
    for (skill in matches) {
        TextButton(onClick = {
            val updated = TextFieldValue(value.text.removeRange(start, end), TextRange(start))
            onPick(skill.name, updated)
        }) { Text(skill.choice().label, maxLines = 2, overflow = TextOverflow.Ellipsis) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InitialMarkRow(mark: MarkView?, onChange: (MarkView?) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    val sheetFocus = LocalFocusManager.current
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button) { sheetFocus.clearFocus(); expanded = true }.heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(stringResource(R.string.new_task_initial_mark), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        if (mark != null) {
            val base = markColor(mark.color)
            val dark = isSystemInDarkTheme()
            val container = if (dark) lerp(base, Color.White, 0.25f).copy(alpha = 0.22f) else base.copy(alpha = 0.14f)
            val tint = if (dark) lerp(base, Color.White, 0.58f) else base
            Surface(shape = CircleShape, color = container, contentColor = tint) {
                Row(
                    Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val icon = markIconResource(mark.glyph)
                    if (icon != null) Icon(
                        painterResource(icon),
                        markName(mark.glyph.removePrefix("i:")),
                        Modifier.size(16.dp),
                    )
                    else Text(mark.glyph, style = MaterialTheme.typography.labelLarge)
                    if (mark.label.isNotEmpty()) Text(mark.label, style = MaterialTheme.typography.labelMedium)
                }
            }
        } else Text(stringResource(R.string.new_task_none))
        Icon(Icons.Outlined.Edit, null, Modifier.size(18.dp))
    }
    if (!expanded) return
    var color by remember { mutableStateOf(mark?.color ?: "blue") }
    var glyph by remember { mutableStateOf(mark?.glyph ?: "i:star") }
    var label by remember { mutableStateOf(mark?.label.orEmpty()) }
    val normalizedGlyph = SessionMarkValidator.normalizeGlyph(glyph)
    val normalizedLabel = SessionMarkValidator.normalizeLabel(label)
    val normalized = if (normalizedGlyph != null && normalizedLabel != null) MarkView(normalizedGlyph, color, normalizedLabel) else null
    AlertDialog(
        onDismissRequest = { expanded = false },
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
        title = { Text(stringResource(R.string.new_task_initial_mark)) },
        text = {
            val focusManager = LocalFocusManager.current
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(R.string.mark_color_label, markName(color)), style = MaterialTheme.typography.titleSmall)
                FlowRow(Modifier.selectableGroup()) {
                    SessionMarkVocab.colors.forEach { name ->
                        val checked = color == name
                        Box(
                            Modifier.size(48.dp).selectable(checked, role = Role.RadioButton) { color = name }
                                .padding(4.dp).background(markColor(name), CircleShape),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                if (checked) Icons.Outlined.Check else Icons.Outlined.Circle,
                                stringResource(R.string.mark_color_label, markName(name)), tint = Color.White,
                            )
                        }
                    }
                }
                FlowRow(Modifier.selectableGroup()) {
                    SessionMarkVocab.icons.forEach { icon ->
                        val resource = markIconResource("i:$icon") ?: return@forEach
                        val checked = glyph == "i:$icon"
                        Box(
                            Modifier.size(48.dp).selectable(checked, role = Role.RadioButton) {
                                focusManager.clearFocus()
                                glyph = "i:$icon"
                            }
                                .padding(4.dp).background(
                                    if (checked) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh,
                                    CircleShape,
                                ),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                painterResource(resource), markName(icon), Modifier.size(20.dp),
                                tint = if (checked) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
                            )
                        }
                    }
                }
                TonalTextField(
                    glyph.takeUnless { it.startsWith("i:") && normalizedGlyph != null }.orEmpty(), { glyph = it },
                    label = stringResource(R.string.mark_glyph_placeholder), singleLine = true,
                    isError = normalizedGlyph == null, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                )
                if (normalizedGlyph == null) Text(stringResource(R.string.mark_glyph_invalid), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error)
                TonalTextField(
                    label, { label = it }, label = stringResource(R.string.mark_short_label),
                    isError = normalizedLabel == null, singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus() }),
                )
                Text(
                    stringResource(R.string.mark_short_label_hint), style = MaterialTheme.typography.bodySmall,
                    color = if (normalizedLabel == null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {
            TextButton(enabled = normalized != null, onClick = { onChange(normalized); expanded = false }) { Text(stringResource(R.string.action_confirm)) }
        },
        dismissButton = {
            Row {
                if (mark != null) TextButton(onClick = { onChange(null); expanded = false }) { Text(stringResource(R.string.mark_clear)) }
                TextButton(onClick = { expanded = false }) { Text(stringResource(R.string.action_cancel)) }
            }
        },
    )
}
