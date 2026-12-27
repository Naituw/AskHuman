package com.naituw.humaninloop.android.ui.agents

import android.net.Uri
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.platform.BiometricAuthHelper
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.android.ui.common.markColor
import com.naituw.humaninloop.android.ui.common.markIconResource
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
fun NewTaskSheet(
    controller: AppController,
    state: EngineState,
    onDismiss: () -> Unit,
    onTaskCreated: (AgentKey) -> Unit,
) {
    val backend = controller.backend
    val activity = LocalActivity.current as? FragmentActivity
    val scope = rememberCoroutineScope()
    var macId by rememberSaveable { mutableStateOf(state.macs.values.firstOrNull { it.online && it.caps.newTask }?.macId) }
    val mac = state.macs[macId]
    val options = state.taskOptions[macId]
    var prepared by rememberSaveable(stateSaver = taskSaver) { mutableStateOf<TaskCreate?>(null) }
    var submitting by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf<String?>(null) }
    var launchJob by remember { mutableStateOf<Job?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    val online = mac?.online == true && mac.caps.newTask && !mac.syncDeferred

    LaunchedEffect(backend, macId, online) {
        error = null
        if (mac != null && online && prepared == null) {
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
                    checkNotNull(activity) { "Device authentication is unavailable in this window." }
                    val confirmed = BiometricAuthHelper.authenticate(activity, "Start ${draft.agentKind} on ${target.displayName}")
                    if (!confirmed) {
                        error = "Authentication cancelled. The task was not sent."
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

    ModalBottomSheet(
        onDismissRequest = { if (!submitting) onDismiss() },
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { it != SheetValue.Hidden || !submitting },
        ),
    ) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("New Task", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
                FilledTonalIconButton(enabled = !submitting, onClick = onDismiss) { Icon(Icons.Outlined.Close, "Close") }
            }
            val form = rememberSaveableStateHolder()
            val task = prepared
            when {
                task != null -> TaskProgress(
                    task, state.tasks[task.clientMsgId], attempt, online, submitting, error,
                    onRetry = { if (mac != null) launchTask(mac, task, emptyList()) },
                    onEdit = { error = null; prepared = null },
                    onCreated = { key -> macId?.let { onTaskCreated(AgentKey(it, key)) } },
                    onDismiss = onDismiss,
                )
                submitting -> {
                    val uploading = progress
                    if (uploading != null) UploadProgress(uploading) { launchJob?.cancel() }
                    else Text("Waiting for confirmation…")
                }
                else -> form.SaveableStateProvider("draft") {
                    Column(
                        Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        TonalSectionCard(contentPadding = 16.dp) {
                            PickerRow(
                                "Mac", mac?.displayName ?: "Choose a Mac",
                                choices = state.macs.values.map { target ->
                                    val status = when {
                                        !target.online -> "Offline"
                                        !target.caps.newTask -> "Update required"
                                        else -> "Online"
                                    }
                                    Choice(target.macId, target.displayName, status, enabled = target.online && target.caps.newTask) {
                                        Icon(deviceIconVector(target.icon), null, Modifier.size(32.dp), MaterialTheme.colorScheme.primary)
                                    }
                                },
                                selectedId = mac?.macId,
                            ) { macId = it }
                            when {
                                mac == null -> Text("Connect to a Mac that supports new tasks.")
                                !online -> Text("Reconnect to this Mac to continue.")
                                options == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                                !options.enabled -> Text(options.blocked ?: "Enable agent tasks in the Mac’s remote control settings.")
                            }
                            if (online && (options == null || !options.enabled || error != null)) {
                                FilledTonalButton(onClick = {
                                    scope.launch {
                                        error = null
                                        agentAction({ error = it }) { backend.loadTaskOptions(mac.macId) }
                                    }
                                }) { Text("Reload task options") }
                            }
                        }
                        if (mac != null && options?.enabled == true) {
                            TaskForm(backend, state, mac, options, online) { draft, files -> launchTask(mac, draft, files) }
                        }
                        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    }
                }
            }
        }
    }
}

@Composable
private fun TaskProgress(
    task: TaskCreate,
    status: TaskStatus?,
    attempt: Int,
    online: Boolean,
    submitting: Boolean,
    error: String?,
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
    LaunchedEffect(task.clientMsgId, attempt, stage, agentKey) {
        if (agentKey != null && (stage == "watching" || stage == "launched")) {
            onCreated(agentKey)
        } else if (stage == "sending") {
            delay(20_000)
            timedOut = true
        }
    }
    val unknown = stage in listOf("lost", "unknown") ||
        (stage == "failed" && status?.reason in listOf("connection", "interrupted", "conflict")) ||
        (stage in listOf("sending", "accepted", "launching", "launched") && (timedOut || disconnected || error != null))
    val failed = stage == "failed" && !unknown
    val active = !unknown && !failed && stage !in listOf("unmatched", "watching")
    TonalSectionCard(modifier = Modifier.verticalScroll(rememberScrollState())) {
        Text(
            when {
                unknown -> "Launch outcome unknown"
                failed -> "Task could not start"
                stage == "unmatched" -> "Task launched. The Mac could not match a session."
                stage == "accepted" -> "Mac accepted the task"
                stage == "launching" -> "Starting agent…"
                stage == "launched" -> "Waiting for the session…"
                stage == "watching" -> "Task launched"
                else -> "Sending task…"
            },
            style = MaterialTheme.typography.titleMedium,
        )
        if (active || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            SessionAvatarWithMark(agentKind = task.agentKind, size = 32.dp, showLabel = false)
            Text(listOfNotNull(task.agentKind, task.model, status?.launchTarget).joinToString(" · "))
        }
        if (task.text.isNotEmpty()) Text(task.text, maxLines = 4, overflow = TextOverflow.Ellipsis)
        (error ?: status?.reason)?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        when {
            unknown -> {
                Text("The task may already be running. Retry with the same request ID to check its outcome.")
                Button(onClick = onRetry, enabled = online && !submitting, modifier = Modifier.fillMaxWidth()) {
                    Text("Retry same task")
                }
            }
            failed -> Button(onClick = onEdit, modifier = Modifier.fillMaxWidth()) { Text("Edit task") }
        }
        TextButton(enabled = !submitting, onClick = onDismiss) { Text("Close") }
    }
}

private val markSaver = Saver<MarkView?, String>(
    save = { mark -> mark?.let { Json.encodeToString(MarkView.serializer(), it) } },
    restore = { Json.decodeFromString(MarkView.serializer(), it) },
)

@Composable
private fun TaskForm(
    backend: RemoteBackend,
    state: EngineState,
    mac: MacRuntimeState,
    options: TaskOptions,
    online: Boolean,
    onSubmit: (TaskCreate, List<Uri>) -> Unit,
) {
    var workspaceId by rememberSaveable(mac.macId) { mutableStateOf(options.workspaces.firstOrNull()?.id) }
    var kind by rememberSaveable(mac.macId) { mutableStateOf(options.agents.firstOrNull { it.ready }?.kind) }
    val workspace = options.workspaces.firstOrNull { it.id == workspaceId }
    val agent = options.agents.firstOrNull { it.kind == kind && it.ready }
    var modelId by rememberSaveable(mac.macId, kind) { mutableStateOf("") }
    val models = agent?.models.orEmpty()
    val model = models.firstOrNull { it.id == modelId }
    val defaultModel = agent?.defaultModel.takeIf { model == null }
    val efforts = (model?.efforts ?: defaultModel?.efforts).orEmpty()
    val defaultEffort = model?.defaultEffort ?: defaultModel?.defaultEffort
    var effort by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf("") }
    var fast by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf(false) }
    var allowMax by rememberSaveable(mac.macId, kind, modelId) { mutableStateOf(false) }
    val speedControl = agent?.kind == "codex" && agent.speedControl == true
    val fastSupported = speedControl && model?.fastSupported == true
    val maxControl = agent?.kind == "cursor" && agent.maxControl == true
    val maxRequired = maxControl && (model?.maxRequired ?: defaultModel?.maxRequired) == true
    var permission by rememberSaveable(mac.macId, kind, options.permissionMode, agent?.permissionSelectable) {
        mutableStateOf<String?>(null)
    }
    var mark by rememberSaveable(mac.macId, kind, stateSaver = markSaver) { mutableStateOf<MarkView?>(null) }
    var todoId by rememberSaveable(mac.macId, workspaceId) { mutableStateOf("") }
    var prompt by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
    var skills by rememberSaveable(mac.macId, workspaceId, kind) { mutableStateOf(arrayListOf<String>()) }
    var files by rememberSaveable(mac.macId) { mutableStateOf(arrayListOf<Uri>()) }
    var loadError by remember(mac.macId, workspaceId, kind) { mutableStateOf<String?>(null) }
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
        PickerRow("Workspace", workspace?.label ?: "Choose a workspace", options.workspaces.map {
            Choice(it.id, it.label, it.subtitle)
        }, searchable = true) { workspaceId = it }
        if (options.workspaces.isEmpty()) Text("No workspaces available on this Mac.")
        SoftDivider()
        PickerRow(
            "Agent", agent?.let { "${it.label} · ${it.subtitle}" } ?: "Choose an agent",
            choices = options.agents.map { option ->
                val readiness = if (option.ready) "Ready" else option.reason ?: "Unavailable"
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
        if (agent == null) {
            Text("No ready agent selected. Check the agent installation on the Mac.")
            return@TonalSectionCard
        }
        if (agent.markPreset == true) InitialMarkRow(mark) { mark = it }
        if (models.isNotEmpty()) {
            SoftDivider()
            val defaultLabel = agent.defaultModel?.label?.let { "Default · $it" } ?: "Agent default"
            PickerRow(
                "Model", model?.label ?: defaultLabel,
                listOf(Choice("", defaultLabel)) + models.map { Choice(it.id, it.label, it.note.orEmpty()) },
                searchable = true,
            ) { modelId = it }
        }
        if (efforts.isNotEmpty()) {
            val defaultLabel = defaultEffort?.let { "Default · $it" } ?: "Agent default"
            PickerRow(
                "Reasoning effort", effort.takeIf { it in efforts } ?: defaultLabel,
                listOf(Choice("", defaultLabel)) + efforts.map { Choice(it, it) },
            ) { effort = it }
        }
        if (speedControl) {
            TaskSwitch("Fast", if (fastSupported) "Uses more quota." else "Choose a model that supports Fast.",
                fast && fastSupported, fastSupported) { fast = it }
        }
        if (maxControl) {
            TaskSwitch("Allow Max", if (maxRequired) "Required for this model." else "May use more quota.",
                allowMax, true) { allowMax = it }
        }
    }
    if (agent == null) return

    TonalSectionCard(title = "Permission mode · Required", contentPadding = 16.dp) {
        val selectable = options.permissionMode == "ask" && agent.permissionSelectable
        val autoOnly = options.permissionMode == "yolo"
        PermissionRow("Ask", if (selectable) "Ask before taking action." else "Use the agent’s permission settings.",
            permission == "default", !autoOnly) { permission = "default" }
        PermissionRow("Auto", "Run commands and change files without asking.",
            permission == "yolo", selectable || autoOnly) { permission = "yolo" }
    }

    val trimmed = prompt.text.trim()
    val count = trimmed.codePointCount(0, trimmed.length)
    TonalSectionCard(contentPadding = 16.dp) {
        if (workspace != null) {
            PickerRow(
                "Existing todo", todo?.text ?: "None",
                listOf(Choice("", "None")) + taskTodos?.todos.orEmpty().map {
                    Choice(it.id, it.text, if (it.attachments > 0uL) "${it.attachments} attachments" else "")
                }, searchable = true,
            ) { todoId = it }
            if (todoId.isNotEmpty() && todo == null) {
                Text("Selected todo unavailable. Choose another todo or None.", color = MaterialTheme.colorScheme.error)
            }
        }
        val skillReady = workspace != null && mac.caps.taskSkills
        if (skillReady || skills.isNotEmpty()) {
            SkillPicker(availableSkills, skills, catalog?.status) { skills = it }
            if (!skillsValid) Text("Remove unavailable skills before starting.", color = MaterialTheme.colorScheme.error)
        }
        loadError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (online && workspace != null && (taskTodos == null || loadError != null || (skillReady && catalog?.status != "ok"))) {
            FilledTonalButton(onClick = { loadError = null; reload++ }) {
                Text(if (skillReady) "Reload todos and skills" else "Reload todos")
            }
        }
        // Slash suggestions need the cursor position and IME composition from TextFieldValue.
        TextField(
            value = prompt,
            onValueChange = { prompt = it },
            label = { Text(if (todo != null) "Additional instructions" else "Task prompt") },
            placeholder = { Text(if (skillReady) "Describe the task or type / for skills" else "Describe the task") },
            supportingText = { Text("$count / 3000") },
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
                prompt = updated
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
                permission = requireNotNull(permission),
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
        Text("Confirm and start")
    }
}

@Composable
private fun TaskSwitch(title: String, hint: String, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            Text(hint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked, onChange, enabled = enabled)
    }
}

@Composable
private fun PermissionRow(title: String, hint: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(selected, enabled, Role.RadioButton, onClick),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        RadioButton(selected, onClick = null, enabled = enabled)
        Column {
            Text(if (enabled) title else "$title · Unavailable", style = MaterialTheme.typography.titleSmall)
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
    selectedId: String? = null,
    onSelect: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clickable(enabled = choices.isNotEmpty()) { expanded = true }.heightIn(min = 52.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (selectedId != null) choices.firstOrNull { it.id == selectedId }?.leading?.invoke()
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(value, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Icon(Icons.Rounded.KeyboardArrowDown, "Choose $title", tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (expanded) {
        ChoiceDialog(title, choices, searchable, onDismiss = { expanded = false }) {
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
    selected: List<String>? = null,
    onDismiss: () -> Unit,
    onSelect: (String) -> Unit,
) {
    var query by remember { mutableStateOf("") }
    val results = choices.filter { it.matches(query.trim()) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (searchable) TonalTextField(
                    query, { query = it }, singleLine = true,
                    label = "Search", leadingIcon = { Icon(Icons.Outlined.Search, null) },
                )
                if (results.isEmpty()) Text("No matches")
                LazyColumn(Modifier.heightIn(max = 360.dp)) {
                    items(results) { choice ->
                        val checked = selected?.contains(choice.id) == true
                        val enabled = choice.enabled && (selected == null || checked || selected.size < MAX_TASK_SKILLS)
                        Row(
                            Modifier.fillMaxWidth().clickable(enabled = enabled) { onSelect(choice.id) }
                                .heightIn(min = 52.dp).padding(vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            if (selected != null) Checkbox(checked, onCheckedChange = null, enabled = enabled)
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
        confirmButton = { TextButton(onClick = onDismiss) { Text(if (selected == null) "Cancel" else "Done") } },
    )
}

private fun SkillOption.choice() = Choice(
    name, listOfNotNull("/$name", displayName).joinToString(" · "),
    listOfNotNull(scope.name.lowercase(), description).joinToString(" · "),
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
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("Skills · ${selected.size}/$MAX_TASK_SKILLS", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        FilledTonalButton(enabled = options.isNotEmpty(), onClick = { expanded = true }) {
            Text(when {
                status == null -> "Loading…"
                status != "ok" -> "Unavailable"
                options.isEmpty() -> "No skills"
                else -> "Choose skills"
            })
        }
    }
    if (selected.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        selected.forEach { name ->
            InputChip(
                selected = true, onClick = { onChange(ArrayList(selected - name)) }, label = { Text("/$name") },
                shape = CircleShape, border = null,
                trailingIcon = { Icon(Icons.Outlined.Close, "Remove $name", Modifier.size(16.dp)) },
            )
        }
    }
    if (expanded) ChoiceDialog(
        "Skills · ${selected.size}/$MAX_TASK_SKILLS", options.map { it.choice() }, searchable = true,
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
        }) { Text(skill.choice().label) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InitialMarkRow(mark: MarkView?, onChange: (MarkView?) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clickable { expanded = true }.heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text("Initial session mark", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        if (mark != null) {
            val tint = markColor(mark.color)
            Surface(shape = CircleShape, color = tint.copy(alpha = 0.14f), contentColor = tint) {
                Row(
                    Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val icon = markIconResource(mark.glyph)
                    if (icon != null) Icon(painterResource(icon), mark.glyph.removePrefix("i:"), Modifier.size(16.dp))
                    else Text(mark.glyph, style = MaterialTheme.typography.labelLarge)
                    if (mark.label.isNotEmpty()) Text(mark.label, style = MaterialTheme.typography.labelMedium)
                }
            }
        } else Text("None")
        Icon(Icons.Outlined.Edit, "Edit initial mark", Modifier.size(18.dp))
    }
    if (!expanded) return
    var color by remember { mutableStateOf(mark?.color ?: "blue") }
    var glyph by remember { mutableStateOf(mark?.glyph ?: "i:star") }
    var label by remember { mutableStateOf(mark?.label.orEmpty()) }
    val normalized = SessionMarkValidator.normalize(MarkView(glyph, color, label))
    AlertDialog(
        onDismissRequest = { expanded = false },
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
        title = { Text("Initial session mark") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Color", style = MaterialTheme.typography.titleSmall)
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    SessionMarkVocab.colors.forEach { name ->
                        FilledIconButton(
                            onClick = { color = name },
                            colors = IconButtonDefaults.filledIconButtonColors(containerColor = markColor(name), contentColor = Color.White),
                        ) {
                            Icon(if (color == name) Icons.Outlined.Check else Icons.Outlined.Circle, name)
                        }
                    }
                }
                Text("Icon or character", style = MaterialTheme.typography.titleSmall)
                FlowRow {
                    SessionMarkVocab.icons.forEach { icon ->
                        val resource = markIconResource("i:$icon") ?: return@forEach
                        FilledTonalIconToggleButton(checked = glyph == "i:$icon", onCheckedChange = { glyph = "i:$icon" }) {
                            Icon(painterResource(resource), icon, Modifier.size(20.dp))
                        }
                    }
                }
                TonalTextField(
                    glyph.takeUnless { it.startsWith("i:") }.orEmpty(), { glyph = it },
                    label = "Single character", singleLine = true,
                    isError = SessionMarkValidator.normalizeGlyph(glyph) == null,
                )
                TonalTextField(
                    label, { label = it }, label = "Label (up to ${SessionMarkVocab.maxLabelChars} characters)",
                    isError = SessionMarkValidator.normalizeLabel(label) == null, singleLine = true,
                )
                if (normalized == null) Text("Choose a valid icon or character and a short label without emoji.",
                    color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            TextButton(enabled = normalized != null, onClick = { onChange(normalized); expanded = false }) { Text("Apply") }
        },
        dismissButton = {
            Row {
                if (mark != null) TextButton(onClick = { onChange(null); expanded = false }) { Text("Remove") }
                TextButton(onClick = { expanded = false }) { Text("Cancel") }
            }
        },
    )
}
