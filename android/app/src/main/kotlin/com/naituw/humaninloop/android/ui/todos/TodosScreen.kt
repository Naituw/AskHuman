package com.naituw.humaninloop.android.ui.todos

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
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

    Column(modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (project != null || todo != null) {
                IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
            }
            Text(when {
                todo != null -> "Todo"
                project != null -> list?.name ?: selected.projects?.projects?.find { it.id == project }?.name.orEmpty()
                else -> "Todos"
            }, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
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
            }) { Icon(Icons.Default.Refresh, "Refresh") }
        }
        var menu by remember { mutableStateOf(false) }
        Box {
            OutlinedButton(enabled = !saving, onClick = { menu = true }) {
                Text(if (cloud) "iCloud (Mac-proxied)" else mac?.displayName ?: "Choose Mac")
                Icon(Icons.Default.ArrowDropDown, contentDescription = null)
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
                else "Via ${mac.displayName} · Automatic failover enabled", style = MaterialTheme.typography.bodySmall)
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
    OutlinedTextField(search, onSearch, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Search projects") })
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
    LazyColumn(contentPadding = PaddingValues(bottom = 24.dp)) {
        if (rows.isEmpty()) item { Text(if (search.isBlank()) "No projects available." else "No matching projects.") }
        items(rows, key = { it.id }) { row ->
            ListItem(
                modifier = Modifier.clickable { select(row.id) },
                headlineContent = { Text(row.name) },
                supportingContent = {
                    Text(listOfNotNull(row.hint, "${row.pending} active", "${row.history} completed",
                        row.macs.takeIf { it.isNotEmpty() }?.joinToString()).joinToString(" · "))
                },
                trailingContent = {
                    BadgeText(when (row.scope) {
                        "cloudOnly" -> "iCloud only"
                        "synced", "shared" -> "Synced"
                        else -> "Local"
                    })
                },
            )
            HorizontalDivider()
        }
        if (catalog.truncated) item { Text("The Mac returned a partial project list.") }
    }
}

@Composable
private fun BadgeText(text: String) {
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, shape = MaterialTheme.shapes.small) {
        Text(text, Modifier.padding(horizontal = 8.dp, vertical = 4.dp), style = MaterialTheme.typography.labelMedium)
    }
}

@Composable
private fun ProjectView(
    list: ProjectTodos, completed: Boolean, setCompleted: (Boolean) -> Unit, enabled: Boolean,
    open: (String) -> Unit, edit: (Edit) -> Unit, change: Change,
) {
    TabRow(selectedTabIndex = if (completed) 1 else 0) {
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
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
            if (completed) {
                if (list.history.isEmpty()) item { Text("No completed todos.") }
                items(list.history, key = { it.id }) { done ->
                    ListItem(
                        modifier = Modifier.clickable { open(done.id) },
                        headlineContent = { Text(done.text) },
                        supportingContent = { Text(listOfNotNull(date(done.doneAtMs), done.doneBy, done.doneOn).joinToString(" · ")) },
                        trailingContent = {
                            TextButton(enabled = enabled, onClick = { change { restoreTodo(list.id, done.id) } }) {
                                Text("Restore")
                            }
                        },
                    )
                }
            } else {
                if (!full) item { Text("Partial queue · Reordering needs the complete list.") }
                if (list.pending.isEmpty()) item { Text("No active todos.") }
                itemsIndexed(list.pending, key = { _, item -> item.id }) { index, item ->
                    OutlinedCard(Modifier.fillMaxWidth()) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(false, { change { completeTodo(list.id, item.id) } }, enabled = enabled)
                            Column(Modifier.weight(1f).clickable { open(item.id) }.padding(vertical = 12.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(item.text)
                                item.claimedBy?.let { BadgeText("Claimed by $it") }
                                val metadata = listOfNotNull(
                                    "Reminder only".takeIf { item.reminderOnly || item.auto },
                                    "Waiting for you".takeIf { item.waiting },
                                    "${item.thread} replies".takeIf { item.thread > 0uL },
                                    "${item.att} files".takeIf { item.att > 0uL },
                                )
                                if (metadata.isNotEmpty()) Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                            }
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
                        Row(Modifier.fillMaxWidth().padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            TextButton(onClick = { open(item.id) }, modifier = Modifier.weight(1f)) { Text("View thread") }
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

private fun date(ms: ULong) = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ms.toLong()))

@Composable
private fun ThreadView(detail: TodoDetail?, enabled: Boolean, edit: (Edit) -> Unit, change: Change) {
    if (detail == null || !detail.found) {
        Text(if (detail == null) "Waiting for todo details…" else "This todo is no longer available.")
        return
    }
    val project = detail.project
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            Text(listOfNotNull(project?.name, detail.state, date(detail.createdAtMs)).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall)
            Text(detail.text, Modifier.padding(vertical = 8.dp), style = MaterialTheme.typography.titleMedium)
            if (detail.reminderOnly) BadgeText("Reminder only")
            detail.claimedBy?.let { who ->
                BadgeText("Claimed by $who")
                if (project != null) TextButton(enabled = enabled,
                    onClick = { change { releaseTodoClaim(project.id, detail.todoId) } }) { Text("Release claim") }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Thread · ${detail.threadTotal}", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (detail.doneAtMs == 0uL && detail.state != "done") {
                    Button(enabled = enabled && project != null, onClick = { edit(Edit.Note(detail.todoId)) }) { Text("Add note") }
                }
            }
        }
        if (detail.thread.isEmpty()) item { Text("No notes yet.") }
        items(detail.thread) { ThreadEntry(it) }
    }
}

@Composable
private fun ThreadEntry(entry: TodoThreadEntry) {
    OutlinedCard(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(listOf(entry.by ?: if (entry.human) "You" else "Agent", entry.kind, date(entry.atMs)).joinToString(" · "),
                style = MaterialTheme.typography.labelMedium)
            Text(entry.text)
            entry.files.forEach { Text("${it.name} · ${it.size} bytes") }
            entry.options.forEach { Text(if (it.recommended) "★ ${it.text}" else "• ${it.text}") }
            entry.answer?.let { answer ->
                HorizontalDivider()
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
            Column {
                if (edit is Edit.Delete) Text(edit.item.text, maxLines = 5, overflow = TextOverflow.Ellipsis)
                else OutlinedTextField(
                    text, { text = it }, enabled = !saving, minLines = 2, maxLines = 6,
                    isError = count > TODO_TEXT_MAX_CHARS, supportingText = { Text("$count / $TODO_TEXT_MAX_CHARS") },
                )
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
            TextButton(enabled = enabled && (deletion || count in 1..TODO_TEXT_MAX_CHARS),
                onClick = { onSave(text, auto) }) { Text(if (deletion) "Delete" else "Save") }
        },
        dismissButton = { TextButton(enabled = !saving, onClick = onDismiss) { Text("Cancel") } },
    )
}
