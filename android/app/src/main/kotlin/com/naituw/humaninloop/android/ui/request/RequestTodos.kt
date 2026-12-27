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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*

@Composable
internal fun RequestTodos(
    editor: RequestEditor, request: RequestView, state: EngineState, mac: MacRuntimeState, enabled: Boolean,
) {
    val ask = request.ask ?: return
    if (ask.isNote || ask.selectOnly || !mac.caps.answerTodos || request.project.key.isBlank()) return
    val draft = editor.draft
    var expanded by rememberSaveable { mutableStateOf(ask.whatsNext || ask.todoQueue || draft.todoIds.isNotEmpty()) }
    val source = TodoSource.Mac(mac.macId)
    val todos = state.todos[source]
    val project = request.project.key
    // Macs identify a project by the first eight digest bytes. The sample backend exposes its list key directly.
    val id = remember(project, todos?.lists?.keys) {
        if (todos?.lists?.containsKey(project) == true) project else sha256Hex(project.encodeToByteArray()).take(16)
    }
    val list = todos?.lists?.get(id)
    val backend = editor.backend
    val scope = rememberCoroutineScope()
    val writable = mac.online && mac.caps.todos && !mac.syncDeferred
    val ready = writable && enabled && state.todoSource == source && todos?.proxyMacId == mac.macId
    var text by rememberSaveable { mutableStateOf("") }
    var completed by rememberSaveable { mutableStateOf<String?>(null) }
    var showingAll by rememberSaveable { mutableStateOf(false) }
    var lastWrite by remember { mutableStateOf<String?>(null) }
    if (expanded && writable) {
        DisposableEffect(source, id) {
            val previous = backend.state.value.todoSource
            scope.launchUi(editor.context) {
                backend.selectTodoSource(source)
                backend.loadTodoList(id)
            }
            onDispose {
                if (previous != source && backend.state.value.todoSource == source) {
                    editor.controller.scope.launchUi(editor.context) { backend.selectTodoSource(previous) }
                }
            }
        }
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
    val rotation by animateFloatAsState(if (expanded) 180f else 0f, label = "Todo chevron")
    TonalCard {
        Column(Modifier.fillMaxWidth().animateContentSize()) {
            Row(Modifier.fillMaxWidth().clickable { expanded = !expanded }.padding(16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Rounded.Checklist, null, Modifier.size(22.dp), tint = MaterialTheme.colorScheme.primary)
                Text("Todos", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (draft.todoIds.isNotEmpty()) Text("${draft.todoIds.size} selected",
                    style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                Icon(Icons.Rounded.ExpandMore, "Toggle todos", Modifier.rotate(rotation),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (!expanded) return@Column
            SoftDivider(Modifier.padding(horizontal = 16.dp))
            Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
                if (!writable) Text(if (!mac.online) "Mac offline" else "Todos unavailable")
                else if (list == null) Text("Loading project todos…")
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
                                    todo.claimedBy?.let { Text("In progress · $it", style = MaterialTheme.typography.labelSmall) }
                                }
                            }
                            IconButton(onClick = {
                                if (selected) choose(draft.todoIds - todo.id)
                                scope.launchUi(editor.context) {
                                    lastWrite = backend.completeTodo(id, todo.id)
                                    completed = todo.id
                                }
                            }, enabled = ready) { Icon(Icons.Rounded.Done, "Complete todo") }
                        }
                    }
                    if (visible.size < queue.size) TextButton({ showingAll = true }) { Text("Show all ${queue.size} todos") }
                    val missing = draft.todoIds - queue.map { it.id }.toSet()
                    if (missing.isNotEmpty()) {
                        TextButton({ choose(draft.todoIds - missing.toSet()) }, enabled = enabled) {
                            Text("Remove ${missing.size} unavailable selections")
                        }
                    }
                    completed?.let { todoId ->
                        TextButton(onClick = {
                            scope.launchUi(editor.context) {
                                lastWrite = backend.restoreTodo(id, todoId)
                                completed = null
                            }
                        }, enabled = ready) { Text("Undo completion") }
                    }
                    todos.lastAck?.takeIf { it.clientMsgId == lastWrite }?.reason?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        TonalTextField(text, { if (it.codePointCount(0, it.length) <= TODO_TEXT_MAX_CHARS) text = it },
                            Modifier.weight(1f), label = "Add todo", enabled = ready)
                        Spacer(Modifier.width(8.dp))
                        FilledTonalIconButton(onClick = {
                            val addition = text
                            scope.launchUi(editor.context) {
                                lastWrite = backend.addTodo(id, addition)
                                if (text == addition) text = ""
                            }
                        }, enabled = ready && text.isNotBlank()) { Icon(Icons.Rounded.Add, "Add todo") }
                    }
                    Text("Selected todos go with the final answer.", Modifier.padding(vertical = 8.dp),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}
