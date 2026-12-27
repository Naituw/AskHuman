@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.inbox.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.RequestView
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
    val haptics = LocalHapticFeedback.current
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
            val syncing = outcome == null && state.syncingRequests(macId)
            LaunchedEffect(outcome) {
                if (outcome != null) {
                    val next = pending.firstOrNull { state.submissionFor(it.key) == null }
                    if (outcome == HistoryOutcome.ANSWERED) {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    }
                    if (outcome == HistoryOutcome.ANSWERED_ELSEWHERE) {
                        Toast.makeText(context, R.string.request_answered_elsewhere, Toast.LENGTH_SHORT).show()
                    }
                    if (next != null && outcome == HistoryOutcome.ANSWERED && preferences.autoAdvance) {
                        val remaining = context.getString(R.string.request_remaining_count, pending.size)
                        Toast.makeText(context, remaining, Toast.LENGTH_SHORT).show()
                        onSwitchRequest(next.key)
                    } else onBack()
                }
            }
            Column(modifier.fillMaxSize().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center) {
                if (syncing) CircularProgressIndicator(Modifier.padding(bottom = 12.dp))
                Text(stringResource(if (syncing) R.string.request_loading else R.string.request_no_longer_pending))
                TextButton(onClick = onBack) { Text(stringResource(R.string.inbox_back_to_inbox)) }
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
                    loadError = e.message ?: context.getString(R.string.error_action_failed)
                }
            }
            val form = editor
            val request = item.view
            if (form == null || request == null) {
                Column(modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    TextButton(onClick = onBack) { Text(stringResource(R.string.inbox_back_to_inbox)) }
                    Text(item.summary.preview, style = MaterialTheme.typography.titleMedium)
                    val loading = mac.online || state.syncingRequests(macId)
                    if (loadError == null && loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(loadError ?: stringResource(if (loading) R.string.request_loading else R.string.request_offline_uncached))
                    TextButton(onClick = { reload++ }) { Text(stringResource(R.string.action_retry)) }
                    if (!loading) OfflineAction(controller, requestKey, onBack)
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
        if (agent != null && mac.caps.sessionHistory) EarlierExchanges(editor, agent, scope) else null
    }
    val pages = state.sessionHistory[agent].orEmpty()
    var info by remember { mutableStateOf(false) }
    var annotations by remember { mutableStateOf(false) }
    var cancel by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    val outbox = remember(state.outbox) { state.submissionFor(editor.key) }
    val ask = request.ask
    val rejection = outbox?.takeIf { ask?.isNote == true && it.isNoteReplyRejection }?.failure
    // A new answer supersedes the failed outbox item. Retry would replay the old wake flag and ID.
    val enabled = (outbox == null || rejection != null) && !editor.submitting
    val needsWake = rejection == "needsWake"
    val canReply = rejection != "unavailable" && ask?.replyMode != "off" &&
        (needsWake || ask?.replyMode == "wake" || ask?.replyMode == "interject")
    val canAnnotate by rememberUpdatedState(enabled && ask != null && mac.caps.annotations &&
        (if (ask.isNote) canReply else !ask.selectOnly && ask.annotatable))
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
            if (outbox != null && rejection == null) SubmissionBanner(outbox, editor, mac.online)
            if (!mac.online) OfflineAction(editor.controller, editor.key, onBack)
            val content: @Composable () -> Unit = {
                Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (history != null) SessionHistorySection(history, pages, browser, mac)
                    if (request.escalated) {
                        Text(stringResource(R.string.request_escalated_notice), color = MaterialTheme.colorScheme.tertiary)
                    }
                    if (request.truncated) Text(stringResource(R.string.request_truncated_notice), color = MaterialTheme.colorScheme.error)
                    if (ask != null) {
                        val messageText = ask.messageAreaText
                        if (ask.isNote || messageText.isNotEmpty() || ask.message.files.isNotEmpty()) {
                            TonalCard {
                                Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                    if (ask.isNote) Text(stringResource(if (ask.awayReport) R.string.inbox_kind_away_report else R.string.note_title),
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
                        if (ask.isNote) NotesGroupView(browser, ask, state, mac, enabled, canReply,
                            needsWake, onSwitch) { annotations = true }
                        else QuestionForm(ask, browser, state, mac, enabled, progress, settled)
                    }
                    request.confirm?.let { ConfirmationView(it, browser, mac, enabled) { cancel = true } }
                    if (search.visible && search.query.isNotBlank() && (ask?.isNote != true || canReply)) {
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
        if (annotations && browser.canAnnotate) AnnotationsSheet(editor, browser, search) { annotations = false }
        AttachmentDialogs(browser, mac)
    }
    val confirm = request.confirm
    if (cancel && confirm != null) {
        ConfirmDismissDialog(confirm, editor, enabled && mac.online) { cancel = false }
    } else if (cancel) AlertDialog(onDismissRequest = { cancel = false }, title = { Text(stringResource(R.string.request_cancel_title)) },
        text = { Text(stringResource(R.string.request_cancel_body)) },
        dismissButton = { TextButton({ cancel = false }) { Text(stringResource(R.string.request_keep)) } },
        confirmButton = {
            TextButton(onClick = {
                cancel = false
                editor.submit { cancelRequest(mac.macId, request.id) }
            }, enabled = enabled && mac.online) { Text(stringResource(R.string.request_cancel_action), color = MaterialTheme.colorScheme.error) }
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
            IconButton(onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
            Row(Modifier.weight(1f).clickable(onClick = info).heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SessionAvatarWithMark(request.agent.kind, mark, size = 36.dp, showLabel = false,
                    cutoutColor = MaterialTheme.colorScheme.surfaceContainerLow)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text("${mac.displayName} · ${request.agent.label}", style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Icon(Icons.Rounded.ExpandMore, stringResource(R.string.request_session_info), Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IconButton({ prev?.let(onSwitch) }, Modifier.size(48.dp), enabled = prev != null) {
                Icon(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.request_prev))
            }
            IconButton({ next?.let(onSwitch) }, Modifier.size(48.dp), enabled = next != null) {
                Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.request_next))
            }
            Box {
                IconButton({ menu = true }, Modifier.size(48.dp)) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.action_more)) }
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem(text = { Text(stringResource(R.string.action_find)) }, onClick = { menu = false; find() })
                    if (history != null) DropdownMenuItem(text = { Text(stringResource(R.string.request_session_history)) },
                        onClick = { menu = false; history() })
                    if (!mac.online || request.confirm == null || request.confirm?.dismissIndex != null) {
                        DropdownMenuItem(
                            text = { Text(stringResource(if (mac.online) R.string.request_cancel_action else R.string.inbox_temp_remove)) },
                            enabled = cancel != null, onClick = { menu = false; cancel?.invoke() },
                        )
                    }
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
        Text(stringResource(R.string.mac_offline_banner), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        TextButton({ confirm = true }) { Text(stringResource(R.string.inbox_temp_remove)) }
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
            Text(item.failure ?: stringResource(R.string.request_waiting_mac), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = {
                editor.controller.scope.launchUi(context) { editor.backend.retrySubmission(item.clientMsgId) }
            }, enabled = online) { Text(stringResource(R.string.action_retry)) }
            TextButton(onClick = {
                editor.controller.scope.launchUi(context) { editor.backend.discardSubmission(item.clientMsgId) }
            }) { Text(stringResource(R.string.action_discard)) }
        }
    }
}
