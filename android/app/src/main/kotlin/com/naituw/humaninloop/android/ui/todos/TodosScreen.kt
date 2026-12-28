package com.naituw.humaninloop.android.ui.todos

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.TabRoot
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.TodoSource
import com.naituw.humaninloop.protocol.ProjectTodos
import com.naituw.humaninloop.protocol.TODO_TEXT_MAX_CHARS
import com.naituw.humaninloop.protocol.TodoDetail
import com.naituw.humaninloop.protocol.TodoItem
import com.naituw.humaninloop.protocol.TodoProjectRow
import com.naituw.humaninloop.protocol.TodoProjects
import com.naituw.humaninloop.protocol.TodoSyncInfo
import com.naituw.humaninloop.protocol.TodoThreadEntry
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import java.text.DateFormat
import java.util.Date

private sealed interface Edit {
    data class Write(val item: TodoItem) : Edit
    data class Delete(val item: TodoItem) : Edit
}

private data class TodoPage(val project: String?, val todo: String?) {
    val depth get() = when {
        todo != null -> 2
        project != null -> 1
        else -> 0
    }
}

private typealias Change = (suspend RemoteBackend.() -> String) -> Unit

private val ProjectTodos.hasFullQueue get() = pending.size.toULong() == pendingTotal

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TodosScreen(
    controller: AppController,
    state: EngineState,
    initialTodoId: String? = null,
    initialTodoMacId: String? = null,
    onConsumedInitialTodo: () -> Unit = {},
    isExpanded: Boolean = false,
    popToRootTick: Int = 0,
    compactBottomBar: (@Composable () -> Unit)? = null,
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
    val addDraft = rememberSaveable(backend, source, project) { mutableStateOf("") }
    val noteDraft = rememberSaveable(backend, source, todo) { mutableStateOf("") }
    val projectsScroll = key(source) { rememberLazyListState() }
    val queueScroll = key(source) { rememberLazyListState() }
    var showEmpty by rememberSaveable(backend, source) { mutableStateOf(false) }
    var showCompleted by rememberSaveable(backend, source) { mutableStateOf(false) }
    var edit by remember(backend, source) { mutableStateOf<Edit?>(null) }
    var error by remember(backend, source) { mutableStateOf<String?>(null) }
    var saving by remember(backend) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val detail = selected.details[todo]
    val projectId = project ?: detail?.project?.id
    val canWrite = available && !saving
    fun back() {
        error = null
        if (todo != null) todo = null else project = null
    }
    LaunchedEffect(popToRootTick) {
        if (popToRootTick > 0) {
            todo = null
            project = null
            error = null
        }
    }
    BackHandler(enabled = project != null || todo != null) { back() }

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
    fun change(onSuccess: () -> Unit = {}, action: suspend RemoteBackend.() -> String) {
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
                        onSuccess()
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
    val reduceMotion = AskHumanMotion.reduceMotion()
    val page: @Composable (TodoPage) -> Unit = { destination ->
        val id = destination.project
        val threadId = destination.todo
        val list = selected.lists[id]
        val thread = selected.details[threadId]
        var reordering by rememberSaveable(id) { mutableStateOf(false) }
        val canReorder = available && list != null && list.hasFullQueue && list.pending.size > 1
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding()) {
            if (threadId == null && id == null) {
                CalmTopBar(title = {
                    TodoSourceMenu(state, enabled = !saving) { next ->
                        sourceChosen = true
                        todo = null
                        project = null
                        scope.launch { read { selectTodoSource(next) } }
                    }
                })
            } else {
                val title = if (threadId != null) {
                    thread?.project?.name ?: thread?.text?.takeIf(String::isNotBlank) ?: stringResource(R.string.todos_detail_title)
                } else {
                    list?.name?.takeIf(String::isNotBlank) ?: selected.projects?.projects?.find { it.id == id }?.name
                        ?: stringResource(R.string.tab_todos)
                }
                CalmTopBar(
                    title = {
                        Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    },
                    navigationIcon = {
                        IconButton(onClick = {
                            if (threadId == null) { project = null; todo = null; error = null }
                            else back()
                        }) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
                    },
                    actions = {
                        if (threadId == null && canReorder) {
                            TextButton(enabled = canWrite, onClick = { reordering = !reordering }) {
                                Text(stringResource(if (reordering) R.string.todos_done_reordering else R.string.todos_reorder))
                            }
                        }
                    },
                )
            }
            if (!available) {
                val reason = when {
                    mac?.caps?.todos == false -> R.string.todos_mac_update
                    mac?.syncDeferred == true -> R.string.status_syncing
                    else -> R.string.status_offline
                }
                CalmNoticeRow(
                    Icons.Rounded.Info, MaterialTheme.colorScheme.onSurfaceVariant,
                    stringResource(R.string.todos_read_only, stringResource(reason)), Modifier.padding(horizontal = 12.dp),
                )
            }
            if (saving) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (edit == null) error?.let { Text(it, Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
            PullToRefreshBox(
                isRefreshing = refreshing, onRefresh = ::refresh,
                modifier = Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
            ) {
                when {
                    threadId != null && thread == null && !available ->
                        TodoPlaceholder(message = stringResource(R.string.todos_unavailable))
                    threadId != null -> ThreadView(thread, canWrite) { change(action = it) }
                    id == null -> Projects(
                        selected.projects, cloud, search, { search = it }, available, projectsScroll,
                        showEmpty, { showEmpty = !showEmpty },
                    ) {
                        showCompleted = false
                        queueScroll.requestScrollToItem(0)
                        project = it
                        todo = null
                    }
                    list == null -> TodoPlaceholder(loading = available)
                    !list.found -> TodoPlaceholder(message = stringResource(R.string.todos_project_gone))
                    else -> ProjectView(
                        list, queueScroll, showCompleted, { showCompleted = !showCompleted },
                        canWrite, canReorder && reordering, todo, ::openTodo, editor,
                    ) { change(action = it) }
                }
            }
            val parent = thread?.project
            if (available && threadId == null && list?.found == true) {
                TodoAddBar(addDraft, canWrite) { text ->
                    change(onSuccess = { addDraft.value = "" }) { addTodo(list.id, text) }
                }
            } else if (available && thread?.found == true && parent != null && !thread.isDone) {
                TodoNoteBar(noteDraft, canWrite) { text ->
                    change(onSuccess = { noteDraft.value = "" }) { addTodoNote(parent.id, thread.todoId, text) }
                }
            } else if (destination.depth > 0) {
                Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
            }
        }
    }
    Box(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        if (isExpanded) {
            Row(Modifier.fillMaxSize()) {
                Box(Modifier.weight(0.42f)) { page(TodoPage(project, null)) }
                VerticalDivider()
                Box(Modifier.weight(0.58f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                    if (todo != null) key(todo) { page(TodoPage(project, todo)) }
                    else Text(
                        stringResource(R.string.todos_select_placeholder), Modifier.padding(24.dp),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else {
            val todoStack = remember(project, todo) {
                buildList {
                    add(TodoPage(null, null))
                    if (project != null) add(TodoPage(project, null))
                    if (todo != null) add(TodoPage(project, todo))
                }
            }
            PushPopHost(
                stack = todoStack,
                reduceMotion = reduceMotion,
                modifier = Modifier.fillMaxSize(),
            ) { destination, _ ->
                if (destination.depth == 0) {
                    TabRoot(compactBottomBar) { page(destination) }
                } else {
                    page(destination)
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
                    is Edit.Write -> updateTodo(projectId, current.item.id, text)
                }
            }
        }
    }
}

@Composable
private fun TodoSourceMenu(state: EngineState, enabled: Boolean, chooseSource: (TodoSource) -> Unit) {
    val source = state.todoSource
    val cloud = source == TodoSource.ICloud
    val mac = state.macs[(source as? TodoSource.Mac)?.macId ?: state.selectedTodos.proxyMacId]
    var menu by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.heightIn(min = 48.dp).clickable(enabled = enabled, role = Role.Button) { menu = true },
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(if (cloud) Icons.Rounded.Cloud else Icons.Rounded.Computer, null, Modifier.size(21.dp))
            Text(
                if (cloud) "iCloud" else mac?.displayName ?: stringResource(R.string.todos_choose_mac),
                Modifier.weight(1f, fill = false), style = MaterialTheme.typography.titleLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            Icon(Icons.Rounded.KeyboardArrowDown, null, Modifier.size(18.dp), MaterialTheme.colorScheme.onSurfaceVariant)
        }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            fun choose(next: TodoSource) {
                menu = false
                if (next != source) chooseSource(next)
            }
            DropdownMenuItem(
                text = {
                    Column {
                        Text(stringResource(R.string.todos_source_icloud))
                        val proxy = state.macs[state.selectedTodos.proxyMacId]
                        if (cloud) Text(
                            if (proxy == null) stringResource(R.string.todos_waiting_proxy)
                            else stringResource(R.string.todos_via_mac, proxy.displayName),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                leadingIcon = { Icon(Icons.Rounded.Cloud, null) },
                trailingIcon = { if (cloud) Icon(Icons.Rounded.Check, null) },
                onClick = { choose(TodoSource.ICloud) },
            )
            state.macs.values.forEach { device ->
                val status = when {
                    !device.caps.todos -> stringResource(R.string.todos_mac_update)
                    !device.online -> stringResource(R.string.status_offline)
                    device.syncDeferred -> stringResource(R.string.status_syncing)
                    else -> stringResource(R.string.status_online)
                }
                DropdownMenuItem(text = { Text("${device.displayName} · $status") },
                    leadingIcon = { Icon(deviceIconVector(device.icon), null) },
                    trailingIcon = { if (!cloud && device.macId == mac?.macId) Icon(Icons.Rounded.Check, null) },
                    onClick = { choose(TodoSource.Mac(device.macId)) })
            }
        }
    }
}

// Keep pull-to-refresh reachable while a source is offline or has no cached data.
@Composable
private fun TodoPlaceholder(loading: Boolean = false, message: String? = null) {
    LazyColumn(Modifier.fillMaxSize()) {
        if (loading) item { SkeletonListPlaceholder() }
        if (message != null) item { Text(message, Modifier.padding(12.dp)) }
    }
}

@Composable
private fun Projects(
    catalog: TodoProjects?, cloud: Boolean, search: String, onSearch: (String) -> Unit,
    available: Boolean, scroll: LazyListState, showEmpty: Boolean, toggleEmpty: () -> Unit,
    select: (String) -> Unit,
) {
    if (catalog == null) {
        TodoPlaceholder(loading = available)
        return
    }
    val (active, empty) = remember(catalog, cloud, search) {
        val projects = catalog.projects.filter { row ->
            if (cloud) row.scope != "localOnly" && row.scope != "local" else row.scope != "cloudOnly"
        }
        val q = search.trim()
        projects.filter { row ->
            listOfNotNull(row.name, row.hint, row.repo, row.agent).any { it.contains(q, ignoreCase = true) }
        }.partition { it.pending > 0uL }
    }
    val hasAnyProjects = catalog.projects.any { row ->
        if (cloud) row.scope != "localOnly" && row.scope != "local" else row.scope != "cloudOnly"
    }
    val query = search.trim()
    val emptyExpanded = showEmpty || query.isNotEmpty()
    LazyColumn(
        Modifier.fillMaxSize(), state = scroll, contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        if (hasAnyProjects) item(key = "search", contentType = "search") {
            val focusManager = LocalFocusManager.current
            TonalSearchField(
                search, onSearch, placeholder = stringResource(R.string.todos_search_projects),
                modifier = Modifier.padding(bottom = 8.dp),
                onSearch = { focusManager.clearFocus() },
            )
        }
        catalog.sync?.let { sync ->
            item(key = "sync", contentType = "sync") {
                Box(Modifier.padding(bottom = 8.dp)) { SyncSummary(sync) }
            }
        }
        if (active.isEmpty() && empty.isEmpty()) item(key = "empty", contentType = "empty") {
            CalmEmptyState(
                Icons.Rounded.Checklist,
                stringResource(if (query.isEmpty()) R.string.todos_empty_projects else R.string.todos_no_matches),
                Modifier.fillParentMaxHeight(0.7f),
            )
        }
        itemsIndexed(
            items = active,
            key = { _, row -> "active|${row.id}" },
            contentType = { _, _ -> "projectRow" },
        ) { index, row ->
            GroupedLazyRow(index = index, count = active.size, dividerLeadingInset = 48.dp) {
                ProjectRowItem(row, select)
            }
        }
        if (empty.isNotEmpty()) {
            item(key = "emptyHeader", contentType = "collapsibleHeader") {
                CollapsibleSectionHeader(
                    title = "${stringResource(R.string.todos_empty_projects_section)} (${empty.size})",
                    expanded = emptyExpanded,
                    toggle = toggleEmpty,
                    enabled = query.isEmpty(),
                    modifier = Modifier.padding(top = if (active.isNotEmpty()) 8.dp else 0.dp),
                )
            }
            if (emptyExpanded) {
                itemsIndexed(
                    items = empty,
                    key = { _, row -> "empty|${row.id}" },
                    contentType = { _, _ -> "projectRow" },
                ) { index, row ->
                    GroupedLazyRow(index = index, count = empty.size, dividerLeadingInset = 48.dp) {
                        ProjectRowItem(row, select)
                    }
                }
            }
        }
        if (catalog.truncated) item(key = "truncated", contentType = "notice") {
            Text(stringResource(R.string.todos_partial_projects), Modifier.padding(top = 8.dp))
        }
    }
}

@Composable
private fun SyncSummary(sync: TodoSyncInfo) {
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
    Text(stringResource(R.string.todos_sync_summary, status, sync.unsynced.toLong()), Modifier.padding(horizontal = 6.dp),
        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun ProjectRowItem(row: TodoProjectRow, select: (String) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { select(row.id) }.padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.Rounded.Folder, null, Modifier.size(24.dp), MaterialTheme.colorScheme.primary)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(row.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val scope = when (row.scope) {
                "cloudOnly" -> R.string.todos_cloud_only
                "synced", "shared" -> R.string.todos_synced
                else -> R.string.todos_local
            }
            Text(
                listOfNotNull(
                    row.hint, stringResource(scope), row.macs.takeIf { it.isNotEmpty() }?.joinToString(),
                    stringResource(R.string.todos_completed_tab, row.history.toLong()).takeIf { row.history > 0uL },
                ).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
        }
        if (row.pending > 0uL) Text(row.pending.toString(), style = MaterialTheme.typography.labelLarge)
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(18.dp), MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun CollapsibleSectionHeader(
    title: String,
    expanded: Boolean,
    toggle: () -> Unit,
    enabled: Boolean = true,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier.fillMaxWidth().clickable(enabled = enabled, onClick = toggle).heightIn(min = 48.dp).padding(horizontal = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (enabled) Icon(
            if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
            stringResource(if (expanded) R.string.action_collapse else R.string.action_expand),
            Modifier.size(18.dp), MaterialTheme.colorScheme.onSurfaceVariant,
        )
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
private fun PendingTodoSummary(item: TodoItem, reordering: Boolean, modifier: Modifier) {
    Column(modifier.padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(item.text, style = MaterialTheme.typography.bodyLarge,
            maxLines = if (reordering) 3 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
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
private fun ThreadBadge(count: ULong) {
    if (count == 0uL) return
    val description = stringResource(R.string.todos_thread_count, count.toLong())
    Row(
        Modifier.background(MaterialTheme.colorScheme.surfaceContainer, CircleShape)
            .padding(horizontal = 7.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(Icons.Rounded.ChatBubbleOutline, description, Modifier.size(14.dp), MaterialTheme.colorScheme.onSurfaceVariant)
        Text(count.toString(), style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
private fun LatestFooter(visible: Int, total: Int) {
    Text(stringResource(R.string.todos_showing_latest, visible, total), Modifier.fillMaxWidth().padding(vertical = 8.dp),
        textAlign = TextAlign.Center, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun ProjectView(
    list: ProjectTodos, scroll: LazyListState, completed: Boolean, toggleCompleted: () -> Unit,
    enabled: Boolean, reordering: Boolean, selected: String?, open: (String) -> Unit, edit: (Edit) -> Unit, change: Change,
) {
    fun move(from: Int, to: Int) {
        val ids = list.pending.map { it.id }.toMutableList()
        ids.add(to, ids.removeAt(from))
        change { reorderTodos(list.id, ids) }
    }
    LazyColumn(
        Modifier.fillMaxSize(), state = scroll, contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        if (!list.hasFullQueue) item(key = "partial", contentType = "notice") {
            Text(stringResource(R.string.todos_partial_queue), Modifier.padding(bottom = 8.dp))
        }
        if (list.pending.isEmpty()) {
            item(key = "emptyActive", contentType = "empty") {
                Text(stringResource(R.string.todos_empty_active), Modifier.padding(12.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        } else {
            itemsIndexed(
                items = list.pending,
                key = { _, item -> "pending|${item.id}" },
                contentType = { _, _ -> "pendingTodo" },
            ) { index, item ->
                val isSelected = selected == item.id
                GroupedLazyRow(
                    index = index,
                    count = list.pending.size,
                    containerColor = if (isSelected) MaterialTheme.colorScheme.primaryContainer
                    else MaterialTheme.colorScheme.surfaceContainerLowest,
                    dividerLeadingInset = 48.dp,
                ) {
                    val complete = stringResource(R.string.todos_complete, item.text)
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        Row(
                            Modifier.fillMaxWidth()
                                .combinedClickable(
                                    onClick = { open(item.id) },
                                    onLongClickLabel = stringResource(R.string.action_more),
                                    onLongClick = if (enabled) ({ menu = true }) else null,
                                ).padding(end = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(
                                false, { change { completeTodo(list.id, item.id) } }, enabled = enabled,
                                modifier = Modifier.semantics { contentDescription = complete },
                            )
                            PendingTodoSummary(item, reordering, Modifier.weight(1f))
                            if (reordering) {
                                IconButton(modifier = Modifier.size(48.dp), enabled = enabled && index > 0,
                                    onClick = { move(index, index - 1) }) {
                                    Icon(Icons.Rounded.ArrowUpward, stringResource(R.string.todos_move_up))
                                }
                                IconButton(modifier = Modifier.size(48.dp), enabled = enabled && index < list.pending.lastIndex,
                                    onClick = { move(index, index + 1) }) {
                                    Icon(Icons.Rounded.ArrowDownward, stringResource(R.string.todos_move_down))
                                }
                            } else if (item.thread > 0uL) {
                                Spacer(Modifier.width(8.dp))
                                ThreadBadge(item.thread)
                            }
                        }
                        DropdownMenu(menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(text = { Text(stringResource(R.string.action_done)) }, onClick = {
                                menu = false
                                change { completeTodo(list.id, item.id) }
                            })
                            DropdownMenuItem(text = { Text(stringResource(R.string.todos_edit)) }, onClick = {
                                menu = false
                                edit(Edit.Write(item))
                            })
                            if (item.claimedBy != null) {
                                DropdownMenuItem(text = { Text(stringResource(R.string.todos_release_claim)) }, onClick = {
                                    menu = false
                                    change { releaseTodoClaim(list.id, item.id) }
                                })
                            }
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.action_delete), color = MaterialTheme.colorScheme.error) },
                                onClick = { menu = false; edit(Edit.Delete(item)) },
                            )
                        }
                    }
                }
            }
        }
        if (list.historyTotal > 0uL) {
            item(key = "completedHeader", contentType = "collapsibleHeader") {
                CollapsibleSectionHeader(
                    title = stringResource(R.string.todos_completed_tab, list.historyTotal.toLong()),
                    expanded = completed,
                    toggle = toggleCompleted,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
            if (completed) {
                val hasLatestFooter = list.history.size < list.historyTotal.toInt()
                val totalRows = list.history.size + if (hasLatestFooter) 1 else 0
                itemsIndexed(
                    items = list.history,
                    key = { _, done -> "done|${done.id}" },
                    contentType = { _, _ -> "doneTodo" },
                ) { index, done ->
                    val isSelected = selected == done.id
                    GroupedLazyRow(
                        index = index,
                        count = totalRows,
                        containerColor = if (isSelected) MaterialTheme.colorScheme.primaryContainer
                        else MaterialTheme.colorScheme.surfaceContainerLowest,
                    ) {
                        Row(
                            Modifier.fillMaxWidth()
                                .clickable { open(done.id) }.padding(start = 14.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(done.text, style = MaterialTheme.typography.bodyLarge)
                                Text(listOfNotNull(date(done.doneAtMs), done.doneBy, done.doneOn).joinToString(" · "),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            ThreadBadge(done.thread)
                            TextButton(enabled = enabled, onClick = { change { restoreTodo(list.id, done.id) } }) {
                                Text(stringResource(R.string.todos_restore))
                            }
                        }
                    }
                }
                if (hasLatestFooter) {
                    item(key = "latestFooter", contentType = "latestFooter") {
                        GroupedLazyRow(index = totalRows - 1, count = totalRows) {
                            LatestFooter(list.history.size, list.historyTotal.toInt())
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TodoAddBar(draft: MutableState<String>, enabled: Boolean, send: (String) -> Unit) {
    TodoInputBar(draft, enabled, R.string.todos_add_placeholder, R.string.todos_add, send)
}

@Composable
private fun TodoNoteBar(draft: MutableState<String>, enabled: Boolean, send: (String) -> Unit) {
    TodoInputBar(draft, enabled, R.string.todos_note_placeholder, R.string.action_send, send)
}

@Composable
private fun TodoInputBar(
    draft: MutableState<String>, enabled: Boolean, placeholder: Int, action: Int, send: (String) -> Unit,
) {
    val text = draft.value.trim()
    val count = text.codePointCount(0, text.length)
    val canSend = enabled && count in 1..TODO_TEXT_MAX_CHARS
    val focusManager = LocalFocusManager.current
    fun submit() {
        if (!canSend) return
        focusManager.clearFocus()
        send(text)
    }
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow) {
        Column(Modifier.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))) {
            SoftDivider()
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f)) {
                    TonalTextField(
                        draft.value, { draft.value = it }, enabled = enabled, maxLines = 4,
                        shape = RoundedCornerShape(28.dp), placeholder = stringResource(placeholder),
                        isError = count > TODO_TEXT_MAX_CHARS,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                        keyboardActions = KeyboardActions(onSend = { submit() }),
                    )
                    if (count > TODO_TEXT_MAX_CHARS) Text(
                        "$count / $TODO_TEXT_MAX_CHARS", Modifier.align(Alignment.End),
                        color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall,
                    )
                }
                FilledIconButton(onClick = ::submit, enabled = canSend,
                    modifier = Modifier.align(Alignment.Bottom).padding(bottom = 4.dp).size(48.dp)) {
                    Icon(Icons.Rounded.ArrowUpward, stringResource(action))
                }
            }
        }
    }
}

private val TodoDetail.isDone get() = doneAtMs != 0uL || state == "done"

private fun date(ms: ULong) = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ms.toLong()))

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ThreadView(detail: TodoDetail?, enabled: Boolean, change: Change) {
    if (detail == null || !detail.found) {
        TodoPlaceholder(message = stringResource(if (detail == null) R.string.request_waiting_mac else R.string.todos_gone))
        return
    }
    val project = detail.project
    val done = detail.isDone
    LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            GroupedListCard {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(listOfNotNull(project?.name, date(detail.createdAtMs)).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(detail.text, style = MaterialTheme.typography.titleMedium)
                    if (detail.att > 0uL) Text(
                        stringResource(R.string.content_file_count, detail.att.toLong()),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        when {
                            done -> BadgeText(stringResource(R.string.action_done), successTint())
                            detail.state == "waiting" -> BadgeText(stringResource(R.string.todos_waiting_you),
                                AskHumanColors.attentionForeground(isSystemInDarkTheme()))
                            detail.claimedBy == null -> BadgeText(stringResource(R.string.todos_pending))
                        }
                        detail.claimedBy?.let { BadgeText(stringResource(R.string.todos_claimed_by, it), MaterialTheme.colorScheme.primary) }
                    }
                    if (project != null) SoftDivider(Modifier.padding(top = 4.dp))
                    if (!done && project != null) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                                value = detail.reminderOnly, enabled = enabled, role = Role.Switch,
                                onValueChange = { on -> change { setTodoReminderOnly(project.id, detail.todoId, on) } },
                            ),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(stringResource(R.string.todos_remind_only), Modifier.weight(1f))
                            Switch(checked = detail.reminderOnly, onCheckedChange = null, enabled = enabled)
                        }
                    }
                    if (project != null) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilledTonalButton(enabled = enabled, onClick = {
                                change {
                                    if (done) restoreTodo(project.id, detail.todoId) else completeTodo(project.id, detail.todoId)
                                }
                            }) {
                                Icon(if (done) Icons.Rounded.Restore else Icons.Rounded.Check, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(stringResource(if (done) R.string.todos_restore else R.string.action_done))
                            }
                            if (!done && detail.claimedBy != null) {
                                TextButton(enabled = enabled, onClick = { change { releaseTodoClaim(project.id, detail.todoId) } }) {
                                    Text(stringResource(R.string.todos_release_claim))
                                }
                            }
                        }
                    }
                }
            }
        }
        item { CalmSectionTitle(stringResource(R.string.todos_thread_count, detail.threadTotal.toLong())) }
        if (detail.thread.isEmpty()) item {
            Text(stringResource(R.string.todos_no_notes), Modifier.padding(horizontal = 6.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        items(detail.thread, key = { it.id }) { ThreadEntry(it) }
        if (detail.thread.size < detail.threadTotal.toInt()) item {
            LatestFooter(detail.thread.size, detail.threadTotal.toInt())
        }
    }
}

@Composable
private fun ThreadEntry(entry: TodoThreadEntry) {
    GroupedListCard {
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
        is Edit.Write -> stringResource(R.string.todos_edit)
    }
    AlertDialog(
        onDismissRequest = { if (!saving) onDismiss() }, title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
