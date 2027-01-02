@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import android.text.format.DateUtils
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.*
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.history.isNoteReceivedOnly
import com.naituw.humaninloop.android.ui.inbox.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.ui.theme.LocalMessageSurfaceColor
import com.naituw.humaninloop.android.ui.theme.NotePalette
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.AskView
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.store.Draft
import com.naituw.humaninloop.store.HistoryOutcome
import com.naituw.humaninloop.store.OutboxItem
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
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
    active: Boolean = true,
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
    val screen = modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)
    val fallback = screen.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))
    BackHandler(enabled = active, onBack = onBack)
    key(backend, requestKey) {
        if (item == null || mac == null) {
            val historyEntry = state.history.find { it.macId == macId && it.request.id == requestId }
            val outcome = historyEntry?.outcome
            if (outcome != null) {
                val answered = outcome == HistoryOutcome.ANSWERED
                val receivedNote = historyEntry.isNoteReceivedOnly
                val next by rememberUpdatedState(if (answered && preferences.autoAdvance) {
                    pending.firstOrNull { state.submissionFor(it.key) == null }
                } else null)
                val title = when (outcome) {
                    HistoryOutcome.ANSWERED -> if (receivedNote) R.string.action_received else R.string.request_sent_receipt
                    HistoryOutcome.CANCELLED -> R.string.request_cancelled_receipt
                    HistoryOutcome.DISMISSED -> R.string.request_dismissed_receipt
                    HistoryOutcome.ANSWERED_ELSEWHERE -> R.string.request_answered_elsewhere
                    else -> R.string.request_no_longer_pending
                }
                val iconTint = when {
                    receivedNote -> AskHumanColors.notePalette(awayReport = false).ink
                    answered -> AskHumanColors.successForeground(isSystemInDarkTheme())
                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                }
                SentReceiptOverlay(
                    icon = if (answered) Icons.Rounded.CheckCircle else Icons.Rounded.Close,
                    iconTint = iconTint,
                    title = stringResource(title),
                    subtitle = if (next != null) stringResource(R.string.request_remaining_count, pending.size) else null,
                    modifier = fallback,
                )
                LaunchedEffect(outcome, active) {
                    if (!active) return@LaunchedEffect
                    if (answered) haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    if (outcome == HistoryOutcome.ANSWERED_ELSEWHERE) {
                        Toast.makeText(context, R.string.request_answered_elsewhere, Toast.LENGTH_SHORT).show()
                    }
                    delay(420)
                    next?.let { onSwitchRequest(it.key) } ?: onBack()
                }
            } else {
                val syncing = state.syncingRequests(macId)
                Column(fallback.padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center) {
                    if (syncing) CircularProgressIndicator(Modifier.padding(bottom = 12.dp))
                    Text(stringResource(if (syncing) R.string.request_loading else R.string.request_no_longer_pending))
                    TextButton(onClick = onBack) { Text(stringResource(R.string.inbox_back_to_inbox)) }
                }
            }
        } else {
            val editor = remember(backend, requestKey) {
                RequestEditor(controller, requestKey, context.applicationContext, Draft(), hasPendingDraft = item.hasDraft)
            }
            var loadError by remember { mutableStateOf<String?>(null) }
            var reload by remember { mutableIntStateOf(0) }
            if (active) {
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
                        // A cached body acquires its page immediately. Let the pool refill after the slide.
                        if (item.view == null) controller.webViewPool.prewarm(context)
                        backend.openRequest(macId, requestId)
                        editor.finishHydration(backend.loadDraft(macId, requestId))
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (e: Exception) {
                        editor.finishHydration(null)
                        loadError = e.message ?: context.getString(R.string.error_action_failed)
                    }
                }
            }
            val request = item.view
            if (request == null) {
                Column(fallback.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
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
                    Column(screen) {
                        loadError?.let { error ->
                            CalmNoticeRow(Icons.Rounded.ErrorOutline, MaterialTheme.colorScheme.error, error,
                                actionLabel = stringResource(R.string.action_retry), onAction = { reload++ })
                        }
                        RequestPage(editor, request, mac, state, pending, item, active, onBack, onSwitchRequest,
                            onOpenAgent, onOpenTodo, onEditSessionMark, Modifier.weight(1f))
                    }
                }
            }
        }
    }
}

@Composable
private fun RequestPage(
    editor: RequestEditor, request: RequestView, mac: MacRuntimeState, state: EngineState,
    pending: List<InboxItem>, currentItem: InboxItem, active: Boolean,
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
    LaunchedEffect(history, mac.online) {
        if (!mac.online) history?.onOffline()
    }
    val pages = state.sessionHistory[agent].orEmpty()
    var info by remember { mutableStateOf(false) }
    var annotations by remember { mutableStateOf(false) }
    var cancel by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    val outbox = remember(state.outbox) { state.submissionFor(editor.key) }
    val ask = request.ask
    val confirm = request.confirm
    val rejection = outbox?.takeIf { ask?.isNote == true && it.isNoteReplyRejection }?.failure
    // A new answer supersedes the failed outbox item. Retry would replay the old wake flag and ID.
    val enabled = (outbox == null || rejection != null) && !editor.submitting && editor.draftLoaded
    val needsWake = rejection == "needsWake"
    val canReply = rejection != "unavailable" && ask?.replyMode != "off" &&
        (needsWake || ask?.replyMode == "wake" || ask?.replyMode == "interject")
    val hasActionBar = if (ask?.isNote == true) canReply || editor.draft.isEmpty else ask != null || confirm != null
    val canAnnotate by rememberUpdatedState(enabled && ask != null && mac.caps.annotations &&
        (if (ask.isNote) canReply else !ask.selectOnly && ask.annotatable))
    var openedTodo by remember { mutableStateOf(false) }
    val openTodo by rememberUpdatedState { todoId: String ->
        openedTodo = true
        onOpenTodo(todoId)
    }
    val openAgent by rememberUpdatedState(onOpenAgent)
    val browser = remember(request) {
        AttachmentBrowser(editor, request, scope, { openTodo(it) }, { openAgent(it) }, { canAnnotate })
    }
    val progress = remember(ask?.questions) { QuestionProgress(maxOf(1, ask?.questions?.size ?: 0)) }
    var settled by remember { mutableStateOf(ask == null || !ask.hasMarkdownBody) }
    val index = pending.indexOfFirst { it.key == editor.key }
    val current = pending.getOrNull(index) ?: currentItem
    val otherNotes = remember(pending, current) {
        val group = current.noteGroup()
        if (group == null) emptyList() else pending.filter { it.key != current.key && it.noteGroup() == group }
    }
    var historyHeight by remember { mutableIntStateOf(0) }
    val showReturn by remember(history) {
        derivedStateOf { history?.expanded == true && scroll.value + scroll.viewportSize / 2 < historyHeight }
    }
    fun historyAction() {
        if (history == null) return
        if (!history.expanded && pages.isNotEmpty()) history.expanded = true
        else history.load(pages, mac.online)
        scope.launch { scroll.scrollTo(0) }
    }
    BackHandler(enabled = active && search.visible, onBack = search::close)
    CompositionLocalProvider(LocalPageSearch provides search) {
        val bottomPadding = if (hasActionBar) Modifier else {
            Modifier.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))
        }
        Column(modifier.fillMaxSize().imePadding().then(bottomPadding).onPreviewKeyEvent { event ->
            when {
                event.type != KeyEventType.KeyDown || !(event.isCtrlPressed || event.isMetaPressed) -> false
                event.key == Key.F -> { search.visible = true; true }
                event.key == Key.G && search.visible -> { search.step(if (event.isShiftPressed) -1 else 1); true }
                else -> false
            }
        }) {
            RequestTopBar(request, mac, onBack, hasNeighbors = pending.size > 1,
                prev = pending.getOrNull(index - 1)?.key, next = pending.getOrNull(index + 1)?.key,
                onSwitch = onSwitch, find = { search.visible = true },
                history = if (history == null) null else ::historyAction,
                cancel = if (enabled) ({ if (mac.online) cancel = true else remove = true }) else null)
            PageFindBar(search)
            if (outbox != null && rejection == null) SubmissionBanner(outbox, editor, mac.online)
            if (!mac.online) OfflineAction(editor.controller, editor.key, onBack)
            val content: @Composable () -> Unit = {
                Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                    if (history != null) SessionHistorySection(history, pages, browser, mac,
                        Modifier.onSizeChanged { historyHeight = it.height })
                    // Even a short request needs enough room to put its header at the top.
                    val room = if (history?.expanded == true) with(LocalDensity.current) { scroll.viewportSize.toDp() } else 0.dp
                    Column(Modifier.fillMaxWidth().heightIn(min = room).padding(bottom = 16.dp)) {
                        RequestPageHeader(request, mac, state) { info = true }
                        if (request.escalated) {
                            Text(stringResource(R.string.request_escalated_notice), Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp),
                                color = MaterialTheme.colorScheme.tertiary)
                        }
                        if (request.truncated) {
                            Text(stringResource(R.string.request_truncated_notice), Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp),
                                color = MaterialTheme.colorScheme.error)
                        }
                        if (ask != null) {
                            RequestMessage(ask, browser, mac, settled) { settled = true }
                            AfterMarkdown(settled) {
                                Column(
                                    Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                                    verticalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    if (ask.isNote) {
                                        NotesGroupView(browser, ask, state, enabled, canReply, needsWake, otherNotes, onSwitch)
                                    } else {
                                        QuestionForm(ask, browser, state, mac, enabled, progress, preserveTodoSource = openedTodo)
                                    }
                                }
                            }
                        }
                        if (confirm != null) ConfirmationView(confirm, browser, mac, enabled)
                        if (search.visible && search.query.isNotBlank() && (ask?.isNote != true || canReply)) {
                            SearchableAnnotations(editor.draft)
                        }
                    }
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth()) {
                if (history != null) {
                    PullToRefreshBox(isRefreshing = history.loading(pages), onRefresh = ::historyAction, modifier = Modifier.fillMaxSize()) {
                        content()
                    }
                } else content()
                androidx.compose.animation.AnimatedVisibility(
                    visible = showReturn, modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp),
                ) {
                    ElevatedButton(onClick = { scope.launch { scroll.animateScrollTo(historyHeight) } }) {
                        Icon(Icons.Rounded.ArrowDownward, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(stringResource(R.string.request_return_to_current))
                    }
                }
            }
            if (hasActionBar) {
                if (ask?.isNote == true) {
                    NoteActionBar(browser, ask, state, mac, enabled, canReply, needsWake, current, otherNotes) { annotations = true }
                } else if (ask != null) {
                    AnswerBar(ask, browser, state, mac, enabled, progress, settled) { annotations = true }
                } else if (confirm != null) {
                    ConfirmActionBar(confirm, browser, mac, enabled) { cancel = true }
                }
            }
        }
        if (info) SessionInfoSheet(editor, state, mac, request, onOpenAgent, onEdit) { info = false }
        if (annotations && browser.canAnnotate) AnnotationsSheet(editor, browser, search) { annotations = false }
        AttachmentDialogs(browser, mac)
    }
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
private fun SearchableAnnotations(draft: Draft) {
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        draft.annotations.forEach { FindText(it.note) }
        draft.attachmentAnnotations.forEach { group ->
            val notes = when (group) {
                is AttachmentAnnotationGroup.Image -> group.marks.mapNotNull { it.note }
                is AttachmentAnnotationGroup.Html -> group.entries.mapNotNull { it.note }
                is AttachmentAnnotationGroup.Text -> group.entries.map { it.note }
            }
            notes.forEach { FindText(it) }
        }
    }
}

@Composable
private fun AfterMarkdown(settled: Boolean, content: @Composable () -> Unit) {
    AnimatedVisibility(
        visible = settled,
        enter = fadeIn(tween(AskHumanMotion.WebRevealFadeMs)),
        exit = ExitTransition.None,
    ) { content() }
}

@Composable
private fun RequestMessage(
    ask: AskView, browser: AttachmentBrowser, mac: MacRuntimeState, settled: Boolean, onSettled: () -> Unit,
) {
    val request = browser.request
    val messageText = ask.messageAreaText
    if (!ask.isNote && messageText.isEmpty() && ask.message.files.isEmpty()) return
    val notePalette = if (ask.isNote) AskHumanColors.notePalette(ask.awayReport) else null
    RequestMessageSurface(notePalette = notePalette) {
        if (ask.isNote) NoteBadge(ask.awayReport)
        if (messageText.isNotEmpty()) {
            if (ask.isMarkdown) RequestMarkdown(messageText, browser, mac, request.inlineAssets,
                request.refs, message = true, onSettled = onSettled)
            else FindText(messageText, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodyLarge)
        }
        if (ask.message.files.isNotEmpty()) {
            AfterMarkdown(settled) {
                Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    AssetList(ask.message.files, browser)
                }
            }
        }
    }
    Spacer(Modifier.height(12.dp))
}

@Composable
internal fun RequestMessageSurface(
    notePalette: NotePalette? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val base = MaterialTheme.colorScheme.surfaceContainerLowest
    if (notePalette != null) {
        val cardBg = notePalette.cardBackground(base)
        Surface(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
            shape = RoundedCornerShape(20.dp),
            color = cardBg,
            contentColor = MaterialTheme.colorScheme.onSurface,
            border = BorderStroke(1.dp, notePalette.cardBorder()),
        ) {
            CompositionLocalProvider(LocalMessageSurfaceColor provides cardBg) {
                Column(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    content = content,
                )
            }
        }
    } else {
        Surface(modifier = Modifier.fillMaxWidth(), color = base) {
            CompositionLocalProvider(LocalMessageSurfaceColor provides base) {
                Column {
                    SoftDivider()
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                        content = content,
                    )
                    SoftDivider()
                }
            }
        }
    }
}

@Composable
private fun RequestPageHeader(request: RequestView, mac: MacRuntimeState, state: EngineState, info: () -> Unit) {
    val mark = mac.marks[request.agentKey]
    val title = state.agents[mac.macId]?.get(request.agentKey)?.title ?: request.sessionTitle
    val origin = listOfNotNull(if (title != null) request.agent.label else null, request.project.name, mac.displayName)
        .filter { it.isNotBlank() }.joinToString(" · ")
    val timestamp = DateUtils.formatDateTime(LocalContext.current, request.createdAt,
        DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_MONTH)
    val meta = listOfNotNull(timestamp, request.sessionInfo?.model, request.sessionInfo?.reasoning)
        .filter { it.isNotBlank() }.joinToString(" · ")
    val secondary = MaterialTheme.colorScheme.onSurfaceVariant
    Row(Modifier.fillMaxWidth().clickable(onClick = info).padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        SessionAvatarWithMark(request.agent.kind, mark, size = 42.dp, showLabel = false,
            cutoutColor = MaterialTheme.colorScheme.background)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(title ?: request.agent.label, Modifier.weight(1f, fill = false).alignByBaseline(),
                    style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                SessionMarkLabel(mark, Modifier.widthIn(max = 96.dp).alignByBaseline())
            }
            Text(origin, style = MaterialTheme.typography.bodySmall, color = secondary,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(meta, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelSmall,
                    color = secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Icon(Icons.Outlined.Info, stringResource(R.string.request_session_info), Modifier.size(14.dp), tint = secondary)
            }
        }
    }
}

@Composable
private fun RequestTopBar(
    request: RequestView, mac: MacRuntimeState, onBack: () -> Unit, hasNeighbors: Boolean,
    prev: RequestKey?, next: RequestKey?, onSwitch: (RequestKey) -> Unit,
    find: () -> Unit, history: (() -> Unit)?, cancel: (() -> Unit)?,
) {
    var menu by remember { mutableStateOf(false) }
    CalmTopBar(
        containerColor = MaterialTheme.colorScheme.background,
        title = {},
        navigationIcon = {
            IconButton(onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
        },
        actions = {
            if (hasNeighbors) {
                IconButton({ prev?.let(onSwitch) }, enabled = prev != null) {
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.request_prev))
                }
                IconButton({ next?.let(onSwitch) }, enabled = next != null) {
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.request_next))
                }
            }
            Box {
                IconButton({ menu = true }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.action_more)) }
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
        },
    )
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
