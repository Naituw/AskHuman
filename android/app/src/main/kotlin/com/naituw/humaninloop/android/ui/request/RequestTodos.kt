package com.naituw.humaninloop.android.ui.request

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.onSubscription

internal suspend fun SharedFlow<EngineEvent>.awaitTodoAck(macId: String, operation: suspend () -> String): TodoAck {
    lateinit var clientMsgId: String
    // Subscribe before sending because the demo backend can acknowledge during the call.
    return onSubscription { clientMsgId = operation() }
        .filterIsInstance<EngineEvent.TodoResult>()
        .first { it.macId == macId && it.ack.clientMsgId == clientMsgId }.ack
}

@Composable
internal fun RequestTodos(
    editor: RequestEditor,
    request: RequestView,
    state: EngineState,
    mac: MacRuntimeState,
    enabled: Boolean,
    preserveTodoSource: Boolean = false,
) {
    val ask = request.ask ?: return
    if (ask.isNote || ask.selectOnly || !mac.caps.answerTodos || request.project.key.isBlank()) return
    val draft = editor.draft
    val hasQueue = ask.whatsNext || ask.todoQueue || draft.todoIds.isNotEmpty()
    var expansion by rememberSaveable { mutableStateOf<Boolean?>(null) }
    val expanded = expansion ?: hasQueue
    val source = TodoSource.Mac(mac.macId)
    val todos = state.todos[source]
    val project = request.project.key
    // Macs identify a project by the first eight digest bytes. The sample backend exposes its list key directly.
    val id = remember(project, todos?.lists?.keys) {
        if (todos?.lists?.containsKey(project) == true) project else sha256Hex(project.encodeToByteArray()).take(16)
    }
    val list = todos?.lists?.get(id)
    val backend = editor.backend
    val writable = mac.online && mac.caps.todos && !mac.syncDeferred
    val scope = key(id, writable) { rememberCoroutineScope() }
    var writing by remember(id, writable) { mutableStateOf(false) }
    var error by remember(id) { mutableStateOf<String?>(null) }
    val ready = writable && enabled && !writing && state.todoSource == source && todos?.proxyMacId == mac.macId
    var text by rememberSaveable { mutableStateOf("") }
    var completed by rememberSaveable { mutableStateOf<String?>(null) }
    var showingAll by rememberSaveable { mutableStateOf(false) }
    fun write(operation: suspend () -> String, onAccepted: () -> Unit) {
        writing = true
        error = null
        scope.launchUi(editor.context) {
            try {
                val ack = editor.controller.events.awaitTodoAck(mac.macId, operation)
                if (ack.status == "ok") onAccepted()
                else error = ack.reason?.takeIf { it.isNotBlank() } ?: editor.context.getString(R.string.error_action_failed)
            } finally {
                writing = false
            }
        }
    }
    val preserveSource by rememberUpdatedState(preserveTodoSource)
    // Animated navigation can keep the departing page composed. Only the open request owns the source.
    if (writable && state.activeRequest == editor.key) {
        DisposableEffect(source) {
            val previous = backend.state.value.todoSource
            onDispose {
                if (!preserveSource && previous != source && backend.state.value.todoSource == source) {
                    editor.controller.scope.launchUi(editor.context) { backend.selectTodoSource(previous) }
                }
            }
        }
        LaunchedEffect(source, id) {
            try {
                backend.selectTodoSource(source)
                backend.loadTodoList(id)
                error = null
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                error = e.message ?: editor.context.getString(R.string.todos_unavailable)
            }
        }
    }
    val undo: @Composable () -> Unit = {
        completed?.let { todoId ->
            TextButton(onClick = {
                write({ backend.restoreTodo(id, todoId) }) { completed = null }
            }, enabled = ready) { Text(stringResource(R.string.todos_undo_completion)) }
        }
    }
    if (!hasQueue && list?.pending.isNullOrEmpty()) {
        undo()
        return
    }
    fun choose(ids: List<String>) {
        val value = if (ids.isNotEmpty() && (ask.todoQueue || ask.whatsNext)) {
            val options = ask.questions.firstOrNull()?.options.orEmpty()
            val end = options.lastIndex.takeIf { options.lastOrNull()?.todo == false }
            draft.copy(answers = draft.answers.mapIndexed { i, a ->
                if (i != 0) a else a.copy(selected = if (ask.single) emptyList() else a.selected.filterNot { it == end })
            })
        } else draft
        editor.save(value.copy(todoIds = ids))
    }
    val rotation by animateFloatAsState(if (expanded) 180f else 0f, label = "todoChevronRotation")
    TonalCard {
        Column(Modifier.fillMaxWidth().animateContentSize()) {
            Row(Modifier.fillMaxWidth().clickable { expansion = !expanded }.padding(14.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Rounded.Checklist, null, Modifier.size(22.dp), tint = MaterialTheme.colorScheme.primary)
                Text(stringResource(R.string.tab_todos), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (draft.todoIds.isNotEmpty()) Text(stringResource(R.string.todos_selection_count, draft.todoIds.size),
                    style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                Icon(Icons.Rounded.ExpandMore, stringResource(if (expanded) R.string.action_collapse else R.string.action_expand),
                    Modifier.rotate(rotation), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (writing) LinearProgressIndicator(Modifier.fillMaxWidth())
            error?.let { Text(it, Modifier.padding(horizontal = 14.dp, vertical = 8.dp), color = MaterialTheme.colorScheme.error) }
            if (!expanded) return@Column
            SoftDivider(Modifier.padding(horizontal = 14.dp))
            Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                if (!writable) Text(stringResource(if (!mac.online) R.string.mac_offline_banner else R.string.todos_unavailable))
                else if (list == null) Text(stringResource(R.string.status_syncing))
                else {
                    val queue = list.pending.sortedBy { it.claimedBy != null }
                    val visible = if (ask.whatsNext && !showingAll) queue.take(5) else queue
                    visible.forEach { todo ->
                        val selected = todo.id in draft.todoIds
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Row(Modifier.weight(1f).toggleable(selected, enabled = ready, role = Role.Checkbox) {
                                choose(when {
                                    selected -> draft.todoIds - todo.id
                                    ask.single && (ask.todoQueue || ask.whatsNext) -> listOf(todo.id)
                                    else -> draft.todoIds + todo.id
                                })
                            }.padding(vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.CenterVertically) {
                                Checkbox(selected, null, enabled = ready)
                                Column {
                                    FindText(todo.text)
                                    todo.claimedBy?.let {
                                        Text(stringResource(R.string.todos_claimed_by, it), style = MaterialTheme.typography.labelSmall)
                                    }
                                }
                            }
                            IconButton(onClick = {
                                write({ backend.completeTodo(id, todo.id) }) {
                                    val current = editor.draft
                                    if (todo.id in current.todoIds) editor.save(current.copy(todoIds = current.todoIds - todo.id))
                                    completed = todo.id
                                }
                            }, enabled = ready) { Icon(Icons.Rounded.Done, stringResource(R.string.todos_complete, todo.text)) }
                        }
                    }
                    if (visible.size < queue.size) TextButton({ showingAll = true }) {
                        Text(stringResource(R.string.inbox_filter_all) + " (${queue.size})")
                    }
                    val missing = draft.todoIds - queue.map { it.id }.toSet()
                    if (missing.isNotEmpty()) {
                        TextButton({ choose(draft.todoIds - missing.toSet()) }, enabled = ready) {
                            Text(stringResource(R.string.todos_remove_unavailable, missing.size))
                        }
                    }
                    undo()
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        TonalTextField(text, { if (it.codePointCount(0, it.length) <= TODO_TEXT_MAX_CHARS) text = it },
                            Modifier.weight(1f), label = stringResource(R.string.todos_add), enabled = ready)
                        Spacer(Modifier.width(8.dp))
                        FilledTonalIconButton(onClick = {
                            val addition = text
                            write({ backend.addTodo(id, addition) }) {
                                if (text == addition) text = ""
                            }
                        }, enabled = ready && text.isNotBlank()) { Icon(Icons.Rounded.Add, stringResource(R.string.todos_add)) }
                    }
                    Text(stringResource(R.string.todos_answer_hint), Modifier.padding(vertical = 8.dp),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}
