package com.naituw.humaninloop.android.ui.todos

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TodosScreen(
    controller: AppController,
    state: EngineState,
    initialTodoId: String? = null,
    initialTodoMacId: String? = null,
    onConsumedInitialTodo: () -> Unit = {},
    isExpanded: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val backend = controller.backend
    val source = state.todoSource
    val proxy = state.selectedTodos.proxyMacId
    val cloud = source == TodoSource.ICloud
    val mac = state.macs[(source as? TodoSource.Mac)?.macId ?: proxy]
    val available = proxy != null && mac?.online == true && mac.caps.todos && !mac.syncDeferred
    // The engine drops the cloud route when its last proxy disconnects, but retains per-Mac reads.
    var lastProxy by rememberSaveable(backend, source) { mutableStateOf<String?>(null) }
    LaunchedEffect(proxy) { if (proxy != null) lastProxy = proxy }
    val cached = lastProxy?.takeIf { cloud && proxy == null }?.let { state.todos[TodoSource.Mac(it)] }
    val selected = cached ?: state.selectedTodos
    var project by rememberSaveable(backend, source) { mutableStateOf<String?>(null) }
    var todo by rememberSaveable(backend) { mutableStateOf<String?>(null) }
    var sourceChosen by rememberSaveable(backend) { mutableStateOf(false) }
    var search by rememberSaveable(backend, source) { mutableStateOf("") }
    var completed by rememberSaveable(backend, source, project) { mutableStateOf(false) }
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
            error = e.message ?: context.getString(R.string.status_connection_error)
        }
    }
    LaunchedEffect(backend) { read { refreshTodos() } }
    val candidates = state.macs.values.filter { it.online && it.caps.todos && !it.syncDeferred }
        .map { TodoSource.Mac(it.macId) }
    val local = if (candidates.all { state.todos[it]?.projects != null }) {
        candidates.singleOrNull { state.todos[it]?.projects?.mode == "local" }
    } else null
    LaunchedEffect(backend, source, initialTodoId, initialTodoMacId) {
        if (initialTodoId != null) {
            val target = initialTodoMacId?.let { TodoSource.Mac(it) }
            if (target != null && source != target) {
                read { selectTodoSource(target) }
                return@LaunchedEffect
            }
            project = null
            todo = initialTodoId
            if (available) read { loadTodoDetail(initialTodoId) }
            onConsumedInitialTodo()
        }
    }
    LaunchedEffect(backend, source, proxy, local, initialTodoId) {
        if (initialTodoId == null && !sourceChosen && cloud && proxy == null && local != null) {
            sourceChosen = true
            read { selectTodoSource(local) }
        }
    }
    LaunchedEffect(backend, source, proxy, projectId, available) {
        if (available && projectId != null) read { loadTodoList(projectId) }
    }
    // Reload the restored selection when a route becomes available or the iCloud proxy changes.
    LaunchedEffect(backend, source, proxy, available) {
        if (initialTodoId == null && available) todo?.let { read { loadTodoDetail(it) } }
    }
    fun openTodo(id: String) {
        todo = id
        if (available) scope.launch { read { loadTodoDetail(id) } }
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
                    ack?.clientMsgId != operation -> error = context.getString(R.string.todos_source_changed)
                    ack.status != "ok" -> error = ack.reason ?: ack.status
                    else -> {
                        if (todo != null && (edit as? Edit.Delete)?.item?.id == todo) todo = null
                        edit = null
                        todo?.let { backend.loadTodoDetail(it) }
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: context.getString(R.string.error_action_failed)
            } finally {
                saving = false
            }
        }
    }

    var refreshing by remember { mutableStateOf(false) }
    fun refresh() {
        refreshing = true
        error = null
        scope.launch {
            try {
                read {
                    refreshTodos()
                    if (available) {
                        projectId?.let { loadTodoList(it) }
                        todo?.let { loadTodoDetail(it) }
                    }
                }
            } finally {
                refreshing = false
            }
        }
    }
    val editor: (Edit) -> Unit = { error = null; edit = it }
    val showList = isExpanded || todo == null
    Column(modifier.fillMaxSize()) {
        if (!available) {
            val reason = when {
                mac?.caps?.todos == false -> R.string.todos_mac_update
                mac?.syncDeferred == true -> R.string.status_syncing
                else -> R.string.status_offline
            }
            Surface(Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.secondaryContainer,
                shape = MaterialTheme.shapes.medium) {
                Text(stringResource(R.string.todos_read_only, stringResource(reason)), Modifier.fillMaxWidth().padding(12.dp))
            }
        }
        if (saving) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (edit == null) error?.let { Text(it, Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
        PullToRefreshBox(isRefreshing = refreshing, onRefresh = ::refresh, modifier = Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxSize()) {
                if (showList) {
                    Column(Modifier.weight(0.42f).fillMaxHeight().padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        val title = if (project == null) stringResource(R.string.tab_todos)
                            else list?.name ?: selected.projects?.projects?.find { it.id == project }?.name.orEmpty()
                        TodoHeader(title, if (project == null) null else ({
                            project = null
                            todo = null
                            error = null
                        }), ::refresh)
                        TodoSourcePicker(state, enabled = !saving) { next ->
                            sourceChosen = true
                            todo = null
                            project = null
                            scope.launch { read { selectTodoSource(next) } }
                        }
                        when {
                            project == null -> Projects(selected.projects, cloud, search, { search = it }, available) {
                                project = it
                                todo = null
                            }
                            list == null -> if (available) LinearProgressIndicator(Modifier.fillMaxWidth())
                            !list.found -> Text(stringResource(R.string.todos_project_gone))
                            else -> ProjectView(list, completed, { completed = it }, canWrite, todo,
                                ::openTodo, editor, ::change)
                        }
                    }
                }
                if (isExpanded) VerticalDivider()
                if (todo != null) {
                    Column(Modifier.weight(0.58f).fillMaxHeight().padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        TodoHeader(stringResource(R.string.todos_detail_title), ::back, if (isExpanded) null else ::refresh)
                        key(todo) { ThreadView(detail, canWrite, editor, ::change) }
                    }
                } else if (isExpanded) {
                    Box(Modifier.weight(0.58f).fillMaxHeight().padding(24.dp), contentAlignment = Alignment.Center) {
                        Text(stringResource(R.string.todos_select_placeholder), style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }

    edit?.let { current ->
        EditDialog(current, canWrite && projectId != null, saving,
            if (!available) stringResource(R.string.todos_read_only, stringResource(R.string.status_offline)) else error,
            onDismiss = { edit = null; error = null },
        ) { text ->
            if (projectId != null) change {
                when (current) {
                    is Edit.Delete -> deleteTodo(projectId, current.item.id)
                    is Edit.Note -> addTodoNote(projectId, current.id, text)
                    is Edit.Write -> if (current.item == null) addTodo(projectId, text)
                    else updateTodo(projectId, current.item.id, text)
                }
            }
        }
    }
}

@Composable
private fun TodoSourcePicker(state: EngineState, enabled: Boolean, chooseSource: (TodoSource) -> Unit) {
    val source = state.todoSource
    val cloud = source == TodoSource.ICloud
    val mac = state.macs[(source as? TodoSource.Mac)?.macId ?: state.selectedTodos.proxyMacId]
    var menu by remember { mutableStateOf(false) }
    Box {
        FilledTonalButton(enabled = enabled, onClick = { menu = true }, shape = CircleShape) {
            Text(if (cloud) stringResource(R.string.todos_source_icloud) else mac?.displayName ?: stringResource(R.string.todos_choose_mac),
                Modifier.weight(1f, fill = false), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.width(6.dp))
            Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, modifier = Modifier.size(18.dp))
        }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            fun choose(next: TodoSource) {
                menu = false
                if (next != source) chooseSource(next)
            }
            DropdownMenuItem(text = { Text(stringResource(R.string.todos_source_icloud)) }, onClick = { choose(TodoSource.ICloud) })
            state.macs.values.forEach { device ->
                val status = when {
                    !device.caps.todos -> stringResource(R.string.todos_mac_update)
                    !device.online -> stringResource(R.string.status_offline)
                    device.syncDeferred -> stringResource(R.string.status_syncing)
                    else -> stringResource(R.string.status_online)
                }
                DropdownMenuItem(text = { Text("${device.displayName} · $status") },
                    onClick = { choose(TodoSource.Mac(device.macId)) })
            }
        }
    }
    if (cloud) {
        Text(if (mac == null) stringResource(R.string.todos_waiting_proxy)
            else stringResource(R.string.todos_via_mac, mac.displayName), Modifier.padding(horizontal = 4.dp),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun TodoHeader(title: String, back: (() -> Unit)?, refresh: (() -> Unit)?) {
    Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        if (back != null) IconButton(onClick = back) {
            Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back))
        }
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (refresh != null) IconButton(onClick = refresh) {
            Icon(Icons.Rounded.Refresh, stringResource(R.string.action_refresh))
        }
    }
}

@Composable
private fun Projects(
    catalog: TodoProjects?, cloud: Boolean, search: String, onSearch: (String) -> Unit,
    available: Boolean, select: (String) -> Unit,
) {
    TonalSearchField(search, onSearch, placeholder = stringResource(R.string.todos_search_projects))
    if (catalog == null) {
        if (available) LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }
    catalog.sync?.let { sync ->
        val status = stringResource(when (sync.paused) {
            "accountChanged" -> R.string.todos_sync_account
            "zoneMissing" -> R.string.todos_sync_zone
            "notSignedIn" -> R.string.todos_sync_sign_in
            "quota" -> R.string.todos_sync_quota
            else -> when {
                sync.paused != null -> R.string.todos_sync_paused
                sync.syncing -> R.string.status_syncing
                sync.helper == "notRunning" -> R.string.todos_sync_stopped
                sync.helper == "incompatible" -> R.string.todos_mac_update
                sync.helper == "unsupported" -> R.string.todos_sync_unsupported
                sync.unsynced > 0uL -> R.string.todos_pending
                else -> R.string.todos_synced
            }
        })
        BadgeText(stringResource(R.string.todos_sync_summary, status, sync.unsynced.toLong()))
    }
    val rows = catalog.projects.filter { row ->
        (if (cloud) row.scope != "localOnly" && row.scope != "local" else row.scope != "cloudOnly") &&
            listOfNotNull(row.name, row.hint, row.repo, row.agent).any { it.contains(search.trim(), ignoreCase = true) }
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        if (rows.isEmpty()) item { Text(if (search.isBlank()) stringResource(R.string.todos_empty_projects) else stringResource(R.string.todos_no_matches)) }
        items(rows, key = { it.id }) { row ->
            TonalCard(onClick = { select(row.id) }) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(row.name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                        when (row.scope) {
                            "cloudOnly" -> BadgeText(stringResource(R.string.todos_cloud_only), MaterialTheme.colorScheme.primary)
                            "synced", "shared" -> BadgeText(stringResource(R.string.todos_synced), successTint())
                            else -> BadgeText(stringResource(R.string.todos_local))
                        }
                    }
                    Text(listOfNotNull(row.hint, stringResource(R.string.todos_active_tab, row.pending.toLong()),
                        stringResource(R.string.todos_completed_tab, row.history.toLong()),
                        row.macs.takeIf { it.isNotEmpty() }?.joinToString()).joinToString(" · "),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (catalog.truncated) item { Text(stringResource(R.string.todos_partial_projects)) }
    }
}

@Composable
private fun successTint() = AskHumanColors.successForeground(isSystemInDarkTheme())

@Composable
private fun BadgeText(text: String, tint: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    val background = tint.copy(alpha = if (isSystemInDarkTheme()) 0.12f else 0.06f)
        .compositeOver(MaterialTheme.colorScheme.surfaceContainerLowest)
    Surface(color = background, contentColor = tint, shape = CircleShape) {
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
                item.claimedBy?.let { BadgeText(stringResource(R.string.todos_claimed_by, it), MaterialTheme.colorScheme.primary) }
                if (item.waiting) {
                    val orange = AskHumanColors.attentionForeground(isSystemInDarkTheme())
                    BadgeText(stringResource(R.string.todos_waiting_you), orange)
                }
            }
        }
        val metadata = listOfNotNull(
            stringResource(R.string.todos_remind_only).takeIf { item.reminderOnly },
            stringResource(R.string.content_file_count, item.att.toLong()).takeIf { item.att > 0uL },
        )
        if (metadata.isNotEmpty()) {
            Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun ThreadPill(count: ULong) {
    val label = stringResource(R.string.todos_thread_count, count.toLong())
    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant) {
        Row(Modifier.padding(start = 10.dp, end = 4.dp, top = 5.dp, bottom = 5.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(label, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(18.dp))
        }
    }
}

@Composable
private fun LatestFooter(visible: Int, total: Int) {
    Text(stringResource(R.string.todos_showing_latest, visible, total), Modifier.fillMaxWidth().padding(vertical = 8.dp),
        textAlign = TextAlign.Center, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun ProjectView(
    list: ProjectTodos, completed: Boolean, setCompleted: (Boolean) -> Unit, enabled: Boolean,
    selected: String?, open: (String) -> Unit, edit: (Edit) -> Unit, change: Change,
) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().selectableGroup().background(colors.surfaceContainerHigh, CircleShape).padding(4.dp)) {
        listOf(
            stringResource(R.string.todos_active_tab, list.pendingTotal.toLong()),
            stringResource(R.string.todos_completed_tab, list.historyTotal.toLong()),
        ).forEachIndexed { index, label ->
            val active = completed == (index == 1)
            Box(
                Modifier.weight(1f).heightIn(min = 48.dp).clip(CircleShape)
                    .background(if (active) colors.surfaceContainerLowest else Color.Transparent)
                    .selectable(active, role = Role.Tab, onClick = { setCompleted(index == 1) })
                    .padding(horizontal = 6.dp, vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(label, style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center,
                    color = if (active) colors.primary else colors.onSurfaceVariant)
            }
        }
    }
    if (!completed) {
        Button(onClick = { edit(Edit.Write()) }, enabled = enabled) { Text(stringResource(R.string.todos_add)) }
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
                if (list.history.isEmpty()) item { Text(stringResource(R.string.todos_empty_completed)) }
                items(list.history, key = { it.id }) { done ->
                    TonalCard(selected = selected == done.id, onClick = { open(done.id) }) {
                        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(done.text, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                                ThreadPill(done.thread)
                            }
                            Text(listOfNotNull(date(done.doneAtMs), done.doneBy, done.doneOn).joinToString(" · "),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween) {
                                BadgeText(stringResource(R.string.action_done), successTint())
                                FilledTonalButton(enabled = enabled, onClick = { change { restoreTodo(list.id, done.id) } }) {
                                    Text(stringResource(R.string.todos_restore))
                                }
                            }
                        }
                    }
                }
                if (list.history.size < list.historyTotal.toInt()) item {
                    LatestFooter(list.history.size, list.historyTotal.toInt())
                }
            } else {
                if (!full) item { Text(stringResource(R.string.todos_partial_queue)) }
                if (list.pending.isEmpty()) item { Text(stringResource(R.string.todos_empty_active)) }
                itemsIndexed(list.pending, key = { _, item -> item.id }) { index, item ->
                    TonalCard(selected = selected == item.id, onClick = { open(item.id) }) {
                        Column(Modifier.padding(horizontal = 4.dp, vertical = 6.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                val complete = stringResource(R.string.todos_complete, item.text)
                                Checkbox(false, { change { completeTodo(list.id, item.id) } }, enabled = enabled,
                                    modifier = Modifier.semantics { contentDescription = complete })
                                PendingTodoSummary(item, Modifier.weight(1f))
                                Box {
                                    var menu by remember { mutableStateOf(false) }
                                    IconButton(enabled = enabled, onClick = { menu = true }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.action_more)) }
                                    DropdownMenu(menu, onDismissRequest = { menu = false }) {
                                        DropdownMenuItem(text = { Text(stringResource(R.string.todos_edit)) }, onClick = { menu = false; edit(Edit.Write(item)) })
                                        if (item.claimedBy != null) {
                                            DropdownMenuItem(text = { Text(stringResource(R.string.todos_release_claim)) }, onClick = {
                                                menu = false
                                                change { releaseTodoClaim(list.id, item.id) }
                                            })
                                        }
                                        DropdownMenuItem(text = { Text(stringResource(R.string.action_delete)) }, onClick = { menu = false; edit(Edit.Delete(item)) })
                                    }
                                }
                            }
                            Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                                IconButton(enabled = enabled && full && index > 0, onClick = { move(index, index - 1) }) {
                                    Icon(Icons.Rounded.ArrowUpward, stringResource(R.string.todos_move_up))
                                }
                                IconButton(enabled = enabled && full && index < list.pending.lastIndex, onClick = { move(index, index + 1) }) {
                                    Icon(Icons.Rounded.ArrowDownward, stringResource(R.string.todos_move_down))
                                }
                                Spacer(Modifier.weight(1f))
                                ThreadPill(item.thread)
                                Spacer(Modifier.width(10.dp))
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
        Text(if (detail == null) stringResource(R.string.request_waiting_mac) else stringResource(R.string.todos_gone))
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
                        when {
                            done -> BadgeText(stringResource(R.string.action_done), successTint())
                            detail.state == "waiting" -> BadgeText(stringResource(R.string.todos_waiting_you),
                                AskHumanColors.attentionForeground(isSystemInDarkTheme()))
                            detail.claimedBy == null -> BadgeText(stringResource(R.string.todos_pending))
                        }
                        detail.claimedBy?.let { BadgeText(stringResource(R.string.todos_claimed_by, it), MaterialTheme.colorScheme.primary) }
                    }
                    if (!done && project != null) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                                value = detail.reminderOnly, enabled = enabled, role = Role.Switch,
                                onValueChange = { on -> change { setTodoReminderOnly(project.id, detail.todoId, on) } },
                            ),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(stringResource(R.string.todos_remind_only), Modifier.weight(1f))
                            Switch(checked = detail.reminderOnly, onCheckedChange = null, enabled = enabled)
                        }
                    }
                    if (detail.claimedBy != null && project != null) {
                        FilledTonalButton(enabled = enabled, onClick = { change { releaseTodoClaim(project.id, detail.todoId) } }) {
                            Text(stringResource(R.string.todos_release_claim))
                        }
                    }
                }
            }
        }
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.todos_thread_count, detail.threadTotal.toLong()), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (!done) {
                    FilledTonalButton(enabled = enabled && project != null, onClick = { edit(Edit.Note(detail.todoId)) }) { Text(stringResource(R.string.todos_add_note)) }
                }
            }
        }
        if (detail.thread.isEmpty()) item { Text(stringResource(R.string.todos_no_notes)) }
        items(detail.thread) { ThreadEntry(it) }
        if (detail.thread.size < detail.threadTotal.toInt()) item {
            LatestFooter(detail.thread.size, detail.threadTotal.toInt())
        }
    }
}

@Composable
private fun ThreadEntry(entry: TodoThreadEntry) {
    TonalCard {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val author = entry.by ?: stringResource(if (entry.human) R.string.todos_you else R.string.session_info_agent)
            val kind = stringResource(if (entry.kind == "question") R.string.inbox_kind_question else R.string.note_title)
            Text(listOf(author, kind, date(entry.atMs)).joinToString(" · "),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(entry.text)
            val context = LocalContext.current
            entry.files.forEach { Text("${it.name} · ${Formatter.formatShortFileSize(context, it.size.toLong())}") }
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
    edit: Edit, enabled: Boolean, saving: Boolean, error: String?,
    onDismiss: () -> Unit, onSave: (String) -> Unit,
) {
    val original = (edit as? Edit.Write)?.item
    var text by remember(edit) { mutableStateOf(original?.text.orEmpty()) }
    val count = text.trim().let { it.codePointCount(0, it.length) }
    val deletion = edit is Edit.Delete
    val title = when (edit) {
        is Edit.Delete -> stringResource(R.string.todos_delete_title)
        is Edit.Note -> stringResource(R.string.todos_add_note)
        is Edit.Write -> if (original == null) stringResource(R.string.todos_add) else stringResource(R.string.todos_edit)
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
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            FilledTonalButton(
                enabled = enabled && (deletion || count in 1..TODO_TEXT_MAX_CHARS),
                onClick = { onSave(text) },
                colors = if (deletion) ButtonDefaults.filledTonalButtonColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                ) else ButtonDefaults.filledTonalButtonColors(),
            ) { Text(if (deletion) stringResource(R.string.action_delete) else stringResource(R.string.action_save)) }
        },
        dismissButton = { TextButton(enabled = !saving, onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}
