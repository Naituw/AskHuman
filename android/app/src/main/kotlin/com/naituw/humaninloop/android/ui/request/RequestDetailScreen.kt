@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.inbox.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.store.Draft
import com.naituw.humaninloop.store.HistoryOutcome
import com.naituw.humaninloop.store.OutboxItem
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
fun RequestDetailScreen(
    controller: AppController,
    state: EngineState,
    requestKey: RequestKey,
    onBack: () -> Unit,
    onSwitchRequest: (RequestKey) -> Unit,
    onOpenAgent: (AgentKey) -> Unit,
    onOpenTodo: (String) -> Unit,
    onEditSessionMark: (macId: String, agentKey: String, currentTitle: String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val context = LocalContext.current
    val holder = rememberSaveableStateHolder()
    val pending = remember(state.inbox) { state.visibleRequests() }
    val item = pending.find { it.key == requestKey }
    val mac = state.macs[requestKey.macId]
    val (macId, requestId) = requestKey
    val preferences by controller.preferences.collectAsState()
    BackHandler(onBack = onBack)
    key(backend, requestKey) {
        if (item == null || mac == null) {
            val outcome = state.history.find { it.macId == macId && it.request.id == requestId }?.outcome
            LaunchedEffect(outcome) {
                if (outcome != null) {
                    val next = pending.firstOrNull { state.submissionFor(it.key) == null }
                    if (outcome == HistoryOutcome.ANSWERED_ELSEWHERE) {
                        Toast.makeText(context, "Already handled on another device", Toast.LENGTH_SHORT).show()
                    }
                    if (next != null && outcome == HistoryOutcome.ANSWERED && preferences.autoAdvance) {
                        Toast.makeText(context, "${pending.size} remaining", Toast.LENGTH_SHORT).show()
                        onSwitchRequest(next.key)
                    } else onBack()
                }
            }
            Column(modifier.fillMaxSize().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center) {
                Text("This request is no longer pending.")
                TextButton(onClick = onBack) { Text("Back to inbox") }
            }
        } else {
            var editor by remember { mutableStateOf<RequestEditor?>(null) }
            var loadError by remember { mutableStateOf<String?>(null) }
            var reload by remember { mutableIntStateOf(0) }
            DisposableEffect(backend, requestKey) {
                onDispose {
                    controller.scope.launchUi(context) {
                        if (backend.state.value.activeRequest == requestKey) backend.closeRequest()
                    }
                }
            }
            LaunchedEffect(reload, mac.online) {
                loadError = null
                try {
                    controller.webViewPool.prewarm(context)
                    backend.openRequest(macId, requestId)
                    if (editor == null) {
                        val value = backend.loadDraft(macId, requestId) ?: Draft()
                        editor = RequestEditor(controller, requestKey, context.applicationContext, value)
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (e: Exception) {
                    loadError = e.message ?: "Could not open request."
                }
            }
            val form = editor
            val request = item.view
            if (form == null || request == null) {
                Column(modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    TextButton(onClick = onBack) { Text("Back to inbox") }
                    Text(item.summary.preview, style = MaterialTheme.typography.titleMedium)
                    if (loadError == null && mac.online) LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(loadError ?: if (mac.online) "Loading request…" else "Mac offline. The full request isn't cached.")
                    TextButton(onClick = { reload++ }) { Text("Retry") }
                    if (!mac.online) OfflineAction(controller, requestKey, onBack)
                }
            } else {
                holder.SaveableStateProvider("$macId/$requestId") {
                    RequestPage(form, request, mac, state, pending, onBack, onSwitchRequest, onOpenAgent, onOpenTodo,
                        onEditSessionMark, modifier)
                }
            }
        }
    }
}

@Composable
private fun RequestPage(
    editor: RequestEditor, request: RequestView, mac: MacRuntimeState, state: EngineState, pending: List<InboxItem>,
    onBack: () -> Unit, onSwitch: (RequestKey) -> Unit, onOpenAgent: (AgentKey) -> Unit, onOpenTodo: (String) -> Unit,
    onEdit: (String, String, String?) -> Unit, modifier: Modifier,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val scroll = rememberScrollState()
    val search = remember { PageSearch() }
    val agent = request.agentKey?.let { AgentKey(mac.macId, it) }
    val history = remember(agent, mac.caps.sessionHistory) {
        if (agent != null && mac.caps.sessionHistory) EarlierExchanges(editor.backend, agent, scope) else null
    }
    val pages = state.sessionHistory[agent].orEmpty()
    var info by remember { mutableStateOf(false) }
    var annotations by remember { mutableStateOf(false) }
    var cancel by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    val outbox = remember(state.outbox) { state.submissionFor(editor.key) }
    val enabled = outbox == null && !editor.submitting
    val ask = request.ask
    val canAnnotate by rememberUpdatedState(enabled && ask != null && mac.caps.annotations &&
        (if (ask.isNote) ask.replyMode in listOf("wake", "interject") else !ask.selectOnly && ask.annotatable))
    val openTodo by rememberUpdatedState(onOpenTodo)
    val browser = remember(request) { AttachmentBrowser(editor, request, scope, { openTodo(it) }, { canAnnotate }) }
    val progress = remember(ask?.questions) { QuestionProgress(maxOf(1, ask?.questions?.size ?: 0)) }
    var settled by remember { mutableStateOf(ask == null || !ask.hasMarkdownBody) }
    val index = pending.indexOfFirst { it.key == editor.key }
    fun historyAction() {
        if (history == null) return
        if (!history.expanded && pages.isNotEmpty()) history.expanded = true
        else history.load(pages, mac.online)
        scope.launch { scroll.scrollTo(0) }
    }
    BackHandler(enabled = search.visible, onBack = search::close)
    CompositionLocalProvider(LocalPageSearch provides search) {
        Column(modifier.fillMaxSize().imePadding().onPreviewKeyEvent { event ->
            when {
                event.type != KeyEventType.KeyDown || !(event.isCtrlPressed || event.isMetaPressed) -> false
                event.key == Key.F -> { search.visible = true; true }
                event.key == Key.G && search.visible -> { search.step(if (event.isShiftPressed) -1 else 1); true }
                else -> false
            }
        }) {
            RequestHeader(request, mac, state, onBack,
                prev = pending.getOrNull(index - 1)?.key, next = pending.getOrNull(index + 1)?.key,
                onSwitch = onSwitch, info = { info = true }, find = { search.visible = true },
                history = if (history == null) null else ::historyAction,
                cancel = if (enabled) ({ if (mac.online) cancel = true else remove = true }) else null)
            PageFindBar(search)
            if (outbox != null) SubmissionBanner(outbox, editor, mac.online)
            if (!mac.online) OfflineAction(editor.controller, editor.key, onBack)
            val content: @Composable () -> Unit = {
                Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (history != null) SessionHistorySection(history, pages, browser, mac)
                    if (request.escalated) {
                        Text("The agent needs your decision during away mode.", color = MaterialTheme.colorScheme.tertiary)
                        AwayActiveBanner(editor.controller, state)
                    }
                    if (request.truncated) Text("This request was shortened by the Mac.", color = MaterialTheme.colorScheme.error)
                    if (ask != null) {
                        val messageText = ask.messageAreaText
                        if (ask.isNote || messageText.isNotEmpty() || ask.message.files.isNotEmpty()) {
                            TonalCard {
                                Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                    if (ask.isNote) Text(if (ask.awayReport) "Away report" else "Note",
                                        style = MaterialTheme.typography.titleLarge)
                                    if (messageText.isNotEmpty()) {
                                        if (ask.isMarkdown) RequestMarkdown(messageText, browser, mac, request.inlineAssets,
                                            request.refs, message = true, onSettled = { settled = true })
                                        else FindText(messageText, style = MaterialTheme.typography.bodyLarge)
                                    }
                                    AssetList(ask.message.files, browser)
                                }
                            }
                        }
                        if (ask.isNote) NotesGroupView(browser, ask, state, mac, enabled, onSwitch) { annotations = true }
                        else QuestionForm(ask, browser, state, mac, enabled, progress, settled)
                    }
                    request.confirm?.let { ConfirmationView(it, browser, mac, enabled) }
                    if (search.visible && search.query.isNotBlank()) {
                        editor.draft.annotations.forEach { FindText(it.note) }
                        editor.draft.attachmentAnnotations.forEach { group ->
                            val notes = when (group) {
                                is AttachmentAnnotationGroup.Image -> group.marks.mapNotNull { it.note }
                                is AttachmentAnnotationGroup.Html -> group.entries.mapNotNull { it.note }
                                is AttachmentAnnotationGroup.Text -> group.entries.map { it.note }
                            }
                            notes.forEach { FindText(it) }
                        }
                    }
                }
            }
            if (history != null) {
                PullToRefreshBox(isRefreshing = false, onRefresh = ::historyAction, modifier = Modifier.weight(1f)) {
                    content()
                }
            } else Box(Modifier.weight(1f)) { content() }
            if (ask != null && !ask.isNote) {
                AnswerBar(ask, browser, state, mac, enabled, progress, settled) { annotations = true }
            }
        }
        if (info) SessionInfoSheet(editor, state, mac, request, onOpenAgent, onEdit) { info = false }
        if (annotations) AnnotationsSheet(editor, browser, search) { annotations = false }
        AttachmentDialogs(browser, mac)
    }
    if (cancel) AlertDialog(onDismissRequest = { cancel = false }, title = { Text("Cancel request?") },
        text = { Text("The Mac will be notified and this request will close.") },
        dismissButton = { TextButton({ cancel = false }) { Text("Keep request") } },
        confirmButton = {
            TextButton(onClick = {
                cancel = false
                editor.submit { cancelRequest(mac.macId, request.id) }
            }, enabled = enabled && mac.online) { Text("Cancel request", color = MaterialTheme.colorScheme.error) }
        })
    if (remove) RemoveOfflineDialog({ remove = false }) {
        remove = false
        editor.controller.scope.launchUi(context) {
            editor.backend.dismissOfflineRequest(mac.macId, request.id)
            onBack()
        }
    }
}

@Composable
private fun RequestHeader(
    request: RequestView, mac: MacRuntimeState, state: EngineState, onBack: () -> Unit,
    prev: RequestKey?, next: RequestKey?, onSwitch: (RequestKey) -> Unit, info: () -> Unit,
    find: () -> Unit, history: (() -> Unit)?, cancel: (() -> Unit)?,
) {
    var menu by remember { mutableStateOf(false) }
    val mark = mac.marks[request.agentKey]
    val title = state.agents[mac.macId]?.get(request.agentKey)?.title ?: request.sessionTitle ?: request.project.name
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow, contentColor = MaterialTheme.colorScheme.onSurface) {
        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
            Row(Modifier.weight(1f).clickable(onClick = info).heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SessionAvatarWithMark(request.agent.kind, mark, size = 36.dp, showLabel = false,
                    cutoutColor = MaterialTheme.colorScheme.surfaceContainerLow)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text("${mac.displayName} · ${request.agent.label}", style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Icon(Icons.Rounded.ExpandMore, "Session info", Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IconButton({ prev?.let(onSwitch) }, Modifier.size(38.dp), enabled = prev != null) {
                Icon(Icons.Rounded.ChevronLeft, "Previous request")
            }
            IconButton({ next?.let(onSwitch) }, Modifier.size(38.dp), enabled = next != null) {
                Icon(Icons.Rounded.ChevronRight, "Next request")
            }
            Box {
                IconButton({ menu = true }, Modifier.size(38.dp)) { Icon(Icons.Rounded.MoreVert, "More actions") }
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem(text = { Text("Find in page") }, onClick = { menu = false; find() })
                    if (history != null) DropdownMenuItem(text = { Text("Session history") },
                        onClick = { menu = false; history() })
                    DropdownMenuItem(text = { Text(if (mac.online) "Cancel request" else "Temporarily remove") },
                        enabled = cancel != null, onClick = { menu = false; cancel?.invoke() })
                }
            }
        }
    }
}

@Composable
private fun OfflineAction(controller: AppController, key: RequestKey, onBack: () -> Unit) {
    var confirm by remember { mutableStateOf(false) }
    val context = LocalContext.current
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        Text("Mac offline", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        TextButton({ confirm = true }) { Text("Temporarily remove") }
    }
    if (confirm) RemoveOfflineDialog({ confirm = false }) {
        confirm = false
        controller.scope.launchUi(context) {
            controller.backend.dismissOfflineRequest(key.macId, key.requestId)
            onBack()
        }
    }
}

@Composable
private fun SubmissionBanner(item: OutboxItem, editor: RequestEditor, online: Boolean) {
    val context = LocalContext.current
    Surface(color = MaterialTheme.colorScheme.secondaryContainer) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(item.failure ?: "Waiting for the Mac…", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = {
                editor.controller.scope.launchUi(context) { editor.backend.retrySubmission(item.clientMsgId) }
            }, enabled = online) { Text("Retry") }
            TextButton(onClick = {
                editor.controller.scope.launchUi(context) { editor.backend.discardSubmission(item.clientMsgId) }
            }) { Text("Discard") }
        }
    }
}
