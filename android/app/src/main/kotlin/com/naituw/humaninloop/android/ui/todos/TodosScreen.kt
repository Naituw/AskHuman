package com.naituw.humaninloop.android.ui.todos

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalSearchField
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.TodoSource
import com.naituw.humaninloop.protocol.ProjectTodos
import com.naituw.humaninloop.protocol.TODO_TEXT_MAX_CHARS
import com.naituw.humaninloop.protocol.TodoDetail
import com.naituw.humaninloop.protocol.TodoItem
import com.naituw.humaninloop.protocol.TodoProjects
import com.naituw.humaninloop.protocol.TodoThreadEntry
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import java.text.DateFormat
import java.util.Date

private sealed interface Edit {
    data class Write(val item: TodoItem? = null) : Edit
    data class Note(val id: String) : Edit
    data class Delete(val item: TodoItem) : Edit
}

private typealias Change = (suspend RemoteBackend.() -> String) -> Unit

@Composable
fun TodosScreen(
    controller: AppController,
    state: EngineState,
    initialTodoId: String? = null,
    initialTodoMacId: String? = null,
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val source = state.todoSource
    val proxy = state.selectedTodos.proxyMacId
    val cloud = source == TodoSource.ICloud
    val mac = state.macs[(source as? TodoSource.Mac)?.macId ?: proxy]
    val available = proxy != null && mac?.online == true && mac.caps.todos && !mac.syncDeferred
    // The engine drops the cloud route when its last proxy disconnects, but retains per-Mac reads.
    var lastProxy by remember(backend, source) { mutableStateOf<String?>(null) }
    LaunchedEffect(proxy) { if (proxy != null) lastProxy = proxy }
    val cached = lastProxy?.takeIf { cloud && proxy == null }?.let { state.todos[TodoSource.Mac(it)] }
    val selected = cached ?: state.selectedTodos
    var project by remember(backend, source) { mutableStateOf<String?>(null) }
    var todo by remember(backend, source) { mutableStateOf<String?>(null) }
    LaunchedEffect(backend, initialTodoId, initialTodoMacId) {
        if (initialTodoId != null) {
            if (initialTodoMacId != null && state.macs.containsKey(initialTodoMacId) &&
                state.todoSource != TodoSource.Mac(initialTodoMacId)
            ) {
                runCatching { backend.selectTodoSource(TodoSource.Mac(initialTodoMacId)) }
            }
            project = null
            todo = initialTodoId
        }
    }
    var search by remember(backend, source) { mutableStateOf("") }
    var completed by remember(backend, project) { mutableStateOf(false) }
    var edit by remember(backend, source) { mutableStateOf<Edit?>(null) }
    var error by remember(backend, source) { mutableStateOf<String?>(null) }
    var saving by remember(backend) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val detail = selected.details[todo]
    val projectId = project ?: detail?.project?.id
    val list = selected.lists[projectId]
    val canWrite = available && !saving
    fun back() {
        error = null
        if (todo != null) todo = null else project = null
    }
    BackHandler(enabled = todo != null || project != null) { back() }

    suspend fun read(action: suspend RemoteBackend.() -> Unit) {
        try {
            backend.action()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: "Could not reach the Mac."
        }
    }
    LaunchedEffect(backend) { read { refreshTodos() } }
    LaunchedEffect(backend, source, proxy, projectId, available) {
        if (available && projectId != null) read { loadTodoList(projectId) }
    }
    LaunchedEffect(backend, source, proxy, todo, available) {
        val id = todo
        if (available && id != null) read { loadTodoDetail(id) }
    }
    fun change(action: suspend RemoteBackend.() -> String) {
        if (!canWrite) return
        saving = true
        error = null
        scope.launch {
            try {
                val operation = backend.action()
                // A synchronous demo operation can finish before the call returns.
                val updated = backend.state.first {
                    it.todoSource != source || it.selectedTodos.proxyMacId != proxy ||
                        it.selectedTodos.lastAck?.clientMsgId == operation
                }
                val ack = updated.selectedTodos.lastAck
                when {
                    ack?.clientMsgId != operation -> error = "Source changed. Check the list before trying again."
                    ack.status != "ok" -> error = ack.reason ?: ack.status
                    else -> {
                        if (edit is Edit.Delete) todo = null
                        edit = null
                        todo?.let { backend.loadTodoDetail(it) }
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: "The Mac could not save this change."
            } finally {
                saving = false
            }
        }
    }

    Column(
        modifier.fillMaxSize().padding(start = 16.dp, top = 8.dp, end = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (project != null || todo != null) {
                IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
            }
            Text(when {
                todo != null -> "Todo"
                project != null -> list?.name ?: selected.projects?.projects?.find { it.id == project }?.name.orEmpty()
                else -> "Todos"
            }, Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            IconButton(onClick = {
                error = null
                scope.launch {
                    read {
                        refreshTodos()
                        if (available) {
                            projectId?.let { loadTodoList(it) }
                            todo?.let { loadTodoDetail(it) }
                        }
                    }
                }
            }) { Icon(Icons.Rounded.Refresh, "Refresh") }
        }
        var menu by remember { mutableStateOf(false) }
        Box {
            FilledTonalButton(enabled = !saving, onClick = { menu = true }, shape = CircleShape) {
                Text(if (cloud) "iCloud (Mac-proxied)" else mac?.displayName ?: "Choose Mac",
                    Modifier.weight(1f, fill = false), maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.width(6.dp))
                Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, modifier = Modifier.size(18.dp))
            }
            DropdownMenu(menu, onDismissRequest = { menu = false }) {
                fun choose(next: TodoSource) {
                    menu = false
                    if (next == source) return
                    todo = null
                    project = null
                    scope.launch { read { selectTodoSource(next) } }
                }
                DropdownMenuItem(text = { Text("iCloud (Mac-proxied)") }, onClick = { choose(TodoSource.ICloud) })
                state.macs.values.forEach { device ->
                    val status = when {
                        !device.caps.todos -> "Mac needs update"
                        !device.online -> "Offline"
                        device.syncDeferred -> "Syncing"
                        else -> "Online"
                    }
                    DropdownMenuItem(text = { Text("${device.displayName} · $status") },
                        onClick = { choose(TodoSource.Mac(device.macId)) })
                }
            }
        }
        if (cloud) {
            Text(if (mac == null) "Automatic failover · Waiting for an online Mac with iCloud sync"
                else "Via ${mac.displayName} · Automatic failover enabled", Modifier.padding(horizontal = 4.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (!available) {
            val reason = when {
                mac?.caps?.todos == false -> "Mac needs update"
                mac?.syncDeferred == true -> "Syncing"
                else -> "Offline"
            }
            Surface(color = MaterialTheme.colorScheme.secondaryContainer, shape = MaterialTheme.shapes.medium) {
                Text("$reason · Read only. Changes won’t be queued.", Modifier.fillMaxWidth().padding(12.dp))
            }
        }
        if (saving) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (edit == null) error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        val editor: (Edit) -> Unit = { error = null; edit = it }
        when {
            todo != null -> ThreadView(detail, canWrite, editor, ::change)
            project == null -> Projects(selected.projects, cloud, search, { search = it }, available) { project = it }
            list == null -> if (available) Text("Loading todos…")
            !list.found -> Text("This project is no longer available.")
            else -> ProjectView(list, completed, { completed = it }, canWrite, { todo = it }, editor, ::change)
        }
    }

    edit?.let { current ->
        EditDialog(current, list?.canAuto == true, canWrite && projectId != null, saving,
            if (!available) "The Mac is offline. Changes won’t be queued." else error,
            onDismiss = { edit = null; error = null },
        ) { text, auto ->
            if (projectId != null) change {
                when (current) {
                    is Edit.Delete -> deleteTodo(projectId, current.item.id)
                    is Edit.Note -> addTodoNote(projectId, current.id, text)
                    is Edit.Write -> if (current.item == null) addTodo(projectId, text, auto)
                    else updateTodo(projectId, current.item.id, text, auto.takeIf { list?.canAuto == true })
                }
            }
        }
    }
}

@Composable
private fun Projects(
    catalog: TodoProjects?, cloud: Boolean, search: String, onSearch: (String) -> Unit,
    available: Boolean, select: (String) -> Unit,
) {
    TonalSearchField(search, onSearch, placeholder = "Search projects")
    if (catalog == null) {
        if (available) Text("Loading projects…")
        return
    }
    catalog.sync?.let { sync ->
        val status = when {
            sync.paused != null -> "Paused · ${sync.paused}"
            sync.syncing -> "Syncing"
            else -> sync.helper
        }
        BadgeText("iCloud · $status · ${sync.unsynced} unsynced")
    }
    val rows = catalog.projects.filter { row ->
        (if (cloud) row.scope != "localOnly" && row.scope != "local" else row.scope != "cloudOnly") &&
            listOfNotNull(row.name, row.hint, row.repo, row.agent).any { it.contains(search.trim(), ignoreCase = true) }
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        if (rows.isEmpty()) item { Text(if (search.isBlank()) "No projects available." else "No matching projects.") }
        items(rows, key = { it.id }) { row ->
            TonalCard(onClick = { select(row.id) }) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(row.name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                        when (row.scope) {
                            "cloudOnly" -> BadgeText("iCloud only", MaterialTheme.colorScheme.primary)
                            "synced", "shared" -> BadgeText("Synced", successTint())
                            else -> BadgeText("Local")
                        }
                    }
                    Text(listOfNotNull(row.hint, "${row.pending} active", "${row.history} completed",
                        row.macs.takeIf { it.isNotEmpty() }?.joinToString()).joinToString(" · "),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (catalog.truncated) item { Text("The Mac returned a partial project list.") }
    }
}

@Composable
private fun successTint() = if (isSystemInDarkTheme()) AskHumanColors.SuccessGreenDark else AskHumanColors.SuccessGreen

@Composable
private fun BadgeText(text: String, tint: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    Surface(color = tint.copy(alpha = 0.12f), contentColor = tint, shape = CircleShape) {
        Text(text, Modifier.padding(horizontal = 10.dp, vertical = 4.dp), style = MaterialTheme.typography.labelMedium)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PendingTodoSummary(item: TodoItem, modifier: Modifier) {
    Column(modifier.padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(item.text, style = MaterialTheme.typography.bodyLarge)
        if (item.claimedBy != null || item.waiting) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                item.claimedBy?.let { BadgeText("Claimed by $it", MaterialTheme.colorScheme.primary) }
                if (item.waiting) {
                    val orange = if (isSystemInDarkTheme()) AskHumanColors.AttentionOrangeDark else AskHumanColors.AttentionOrange
                    BadgeText("Waiting for you", orange)
                }
            }
        }
        val metadata = listOfNotNull(
            "Reminder only".takeIf { item.reminderOnly || item.auto },
            "${item.thread} replies".takeIf { item.thread > 0uL },
            "${item.att} files".takeIf { item.att > 0uL },
        )
        if (metadata.isNotEmpty()) {
            Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun ProjectView(
    list: ProjectTodos, completed: Boolean, setCompleted: (Boolean) -> Unit, enabled: Boolean,
    open: (String) -> Unit, edit: (Edit) -> Unit, change: Change,
) {
    TabRow(selectedTabIndex = if (completed) 1 else 0, divider = { SoftDivider() }) {
        Tab(!completed, onClick = { setCompleted(false) }, text = { Text("Active (${list.pendingTotal})") })
        Tab(completed, onClick = { setCompleted(true) }, text = { Text("Completed (${list.historyTotal})") })
    }
    if (!completed) {
        Button(onClick = { edit(Edit.Write()) }, enabled = enabled) { Text("Add todo") }
    }
    val full = list.pending.size.toULong() == list.pendingTotal
    fun move(from: Int, to: Int) {
        val ids = list.pending.map { it.id }.toMutableList()
        ids.add(to, ids.removeAt(from))
        change { reorderTodos(list.id, ids) }
    }
    key(list.id, completed) {
        LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
            if (completed) {
                if (list.history.isEmpty()) item { Text("No completed todos.") }
                items(list.history, key = { it.id }) { done ->
                    TonalCard(onClick = { open(done.id) }) {
                        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(done.text, style = MaterialTheme.typography.bodyLarge)
                            Text(listOfNotNull(date(done.doneAtMs), done.doneBy, done.doneOn).joinToString(" · "),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween) {
                                BadgeText("Done", successTint())
                                FilledTonalButton(enabled = enabled, onClick = { change { restoreTodo(list.id, done.id) } }) {
                                    Text("Restore")
                                }
                            }
                        }
                    }
                }
            } else {
                if (!full) item { Text("Partial queue · Reordering needs the complete list.") }
                if (list.pending.isEmpty()) item { Text("No active todos.") }
                itemsIndexed(list.pending, key = { _, item -> item.id }) { index, item ->
                    TonalCard(onClick = { open(item.id) }) {
                        Column(Modifier.padding(start = 4.dp, top = 6.dp, end = 4.dp, bottom = 10.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Checkbox(false, { change { completeTodo(list.id, item.id) } }, enabled = enabled)
                                PendingTodoSummary(item, Modifier.weight(1f))
                                Box {
                                    var menu by remember { mutableStateOf(false) }
                                    IconButton(enabled = enabled, onClick = { menu = true }) { Icon(Icons.Default.MoreVert, "Todo actions") }
                                    DropdownMenu(menu, onDismissRequest = { menu = false }) {
                                        DropdownMenuItem(text = { Text("Edit") }, onClick = { menu = false; edit(Edit.Write(item)) })
                                        if (item.claimedBy != null) {
                                            DropdownMenuItem(text = { Text("Release claim") }, onClick = {
                                                menu = false
                                                change { releaseTodoClaim(list.id, item.id) }
                                            })
                                        }
                                        DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; edit(Edit.Delete(item)) })
                                    }
                                }
                            }
                            Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                                FilledTonalButton(onClick = { open(item.id) }, modifier = Modifier.weight(1f)) {
                                    Text("View thread")
                                }
                                IconButton(enabled = enabled && full && index > 0, onClick = { move(index, index - 1) }) {
                                    Icon(Icons.Default.ArrowUpward, "Move up")
                                }
                                IconButton(enabled = enabled && full && index < list.pending.lastIndex, onClick = { move(index, index + 1) }) {
                                    Icon(Icons.Default.ArrowDownward, "Move down")
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun date(ms: ULong) = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ms.toLong()))

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ThreadView(detail: TodoDetail?, enabled: Boolean, edit: (Edit) -> Unit, change: Change) {
    if (detail == null || !detail.found) {
        Text(if (detail == null) "Waiting for todo details…" else "This todo is no longer available.")
        return
    }
    val project = detail.project
    val done = detail.doneAtMs != 0uL || detail.state == "done"
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            TonalCard {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(listOfNotNull(project?.name, date(detail.createdAtMs)).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(detail.text, style = MaterialTheme.typography.titleMedium)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (done) BadgeText("Done", successTint())
                        else if (detail.state != "claimed" || detail.claimedBy == null) {
                            BadgeText(detail.state.replaceFirstChar { it.uppercaseChar() })
                        }
                        if (detail.reminderOnly) BadgeText("Reminder only")
                        detail.claimedBy?.let { BadgeText("Claimed by $it", MaterialTheme.colorScheme.primary) }
                    }
                    if (detail.claimedBy != null && project != null) {
                        FilledTonalButton(enabled = enabled, onClick = { change { releaseTodoClaim(project.id, detail.todoId) } }) {
                            Text("Release claim")
                        }
                    }
                }
            }
        }
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Thread · ${detail.threadTotal}", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (!done) {
                    FilledTonalButton(enabled = enabled && project != null, onClick = { edit(Edit.Note(detail.todoId)) }) { Text("Add note") }
                }
            }
        }
        if (detail.thread.isEmpty()) item { Text("No notes yet.") }
        items(detail.thread) { ThreadEntry(it) }
    }
}

@Composable
private fun ThreadEntry(entry: TodoThreadEntry) {
    TonalCard {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(listOf(entry.by ?: if (entry.human) "You" else "Agent", entry.kind, date(entry.atMs)).joinToString(" · "),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(entry.text)
            entry.files.forEach { Text("${it.name} · ${it.size} bytes") }
            entry.options.forEach { Text(if (it.recommended) "★ ${it.text}" else "• ${it.text}") }
            entry.answer?.let { answer ->
                SoftDivider()
                Text(listOfNotNull(answer.by, date(answer.atMs)).joinToString(" · "), style = MaterialTheme.typography.labelMedium)
                answer.selected.forEach { Text(it) }
                answer.text?.let { Text(it) }
            }
        }
    }
}

@Composable
private fun EditDialog(
    edit: Edit, canAuto: Boolean, enabled: Boolean, saving: Boolean, error: String?,
    onDismiss: () -> Unit, onSave: (String, Boolean) -> Unit,
) {
    val original = (edit as? Edit.Write)?.item
    var text by remember(edit) { mutableStateOf(original?.text.orEmpty()) }
    var auto by remember(edit) { mutableStateOf(original?.auto ?: false) }
    val count = text.trim().let { it.codePointCount(0, it.length) }
    val deletion = edit is Edit.Delete
    val title = when (edit) {
        is Edit.Delete -> "Delete this todo?"
        is Edit.Note -> "Add note"
        is Edit.Write -> if (original == null) "Add todo" else "Edit todo"
    }
    AlertDialog(
        onDismissRequest = { if (!saving) onDismiss() }, title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (edit is Edit.Delete) Text(edit.item.text, maxLines = 5, overflow = TextOverflow.Ellipsis)
                else {
                    val tooLong = count > TODO_TEXT_MAX_CHARS
                    TonalTextField(text, { text = it }, enabled = !saving, minLines = 2, maxLines = 6, isError = tooLong)
                    Text("$count / $TODO_TEXT_MAX_CHARS", Modifier.align(Alignment.End),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (tooLong) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (edit is Edit.Write) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("Reminder only", Modifier.weight(1f))
                        Switch(if (canAuto) auto else original?.reminderOnly == true, { auto = it }, enabled = canAuto && !saving)
                    }
                    if (!canAuto) Text("Change this setting on your Mac.", style = MaterialTheme.typography.bodySmall)
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            FilledTonalButton(
                enabled = enabled && (deletion || count in 1..TODO_TEXT_MAX_CHARS),
                onClick = { onSave(text, auto) },
                colors = if (deletion) ButtonDefaults.filledTonalButtonColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                ) else ButtonDefaults.filledTonalButtonColors(),
            ) { Text(if (deletion) "Delete" else "Save") }
        },
        dismissButton = { TextButton(enabled = !saving, onClick = onDismiss) { Text("Cancel") } },
    )
}
