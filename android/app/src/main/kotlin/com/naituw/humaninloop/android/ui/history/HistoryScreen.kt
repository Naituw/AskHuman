package com.naituw.humaninloop.android.ui.history

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.DeepLinkTarget
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.TabRoot
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.request.AssetList
import com.naituw.humaninloop.android.ui.request.AttachmentBrowser
import com.naituw.humaninloop.android.ui.request.AttachmentDialogs
import com.naituw.humaninloop.android.ui.request.Document
import com.naituw.humaninloop.android.ui.request.FindText
import com.naituw.humaninloop.android.ui.request.InlineMarkdownText
import com.naituw.humaninloop.android.ui.request.LocalPageSearch
import com.naituw.humaninloop.android.ui.request.NoteBadge
import com.naituw.humaninloop.android.ui.request.NoteReceivedChip
import com.naituw.humaninloop.android.ui.request.PageFindBar
import com.naituw.humaninloop.android.ui.request.PageSearch
import com.naituw.humaninloop.android.ui.request.RequestAttachmentTile
import com.naituw.humaninloop.android.ui.request.RequestEditor
import com.naituw.humaninloop.android.ui.request.RequestMarkdown
import com.naituw.humaninloop.android.ui.request.RequestMessageSurface
import com.naituw.humaninloop.android.ui.request.isRasterImage
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.engine.isDirectAsk
import com.naituw.humaninloop.engine.messageAreaText
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.AnswerItem
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.ImageMark
import com.naituw.humaninloop.protocol.ImageMarkGeometry
import com.naituw.humaninloop.protocol.InlineAssetRef
import com.naituw.humaninloop.protocol.RefView
import com.naituw.humaninloop.protocol.SessionAttachmentAnnotation
import com.naituw.humaninloop.protocol.SessionExchange
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.TaskSpeed
import com.naituw.humaninloop.store.AssetKey
import com.naituw.humaninloop.store.Draft
import com.naituw.humaninloop.store.HistoryEntry
import com.naituw.humaninloop.store.HistoryOutcome
import com.naituw.humaninloop.store.SavedTitleTimeline
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.util.Date

private const val HISTORY_ROOT_KEY = "history_root"

private fun date(ms: Long) = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(ms))

private data class HistoryRow(
    val entry: HistoryEntry,
    val key: AgentKey?,
    val title: String?,
    val changes: List<SessionTitleChange>,
    val former: String?,
) {
    val message get() = entry.request.ask?.message?.text ?: entry.request.confirm?.detail?.bodyMd.orEmpty()
    val heading get() = title ?: entry.request.confirm?.title ?: entry.request.agent.label
}

internal val HistoryEntry.hasNoteReply get() = answers.any {
    !it.text.isNullOrBlank() || it.images.isNotEmpty() || it.files.isNotEmpty()
} || annotations.isNotEmpty() || attachmentAnnotations.isNotEmpty()

internal val HistoryEntry.isNoteReceivedOnly get() =
    outcome == HistoryOutcome.ANSWERED &&
        by == null &&
        request.ask?.isNote == true &&
        !hasNoteReply &&
        answers.singleOrNull()?.let { it.q == 0 && it.sel == listOf(0) } == true

private val HistoryEntry.outcomeLabel get() = when (outcome) {
    HistoryOutcome.ANSWERED -> when {
        isNoteReceivedOnly -> R.string.action_received
        request.ask?.isNote == true && hasNoteReply -> R.string.note_reply
        else -> R.string.history_outcome_answered
    }
    HistoryOutcome.ANSWERED_ELSEWHERE -> R.string.history_outcome_elsewhere
    HistoryOutcome.CANCELLED -> R.string.history_outcome_cancelled
    HistoryOutcome.EXPIRED -> R.string.confirm_expired
    HistoryOutcome.DISMISSED -> R.string.history_outcome_dismissed
    HistoryOutcome.ENDED -> R.string.agents_phase_ended
}

private fun historyRows(
    context: Context,
    history: List<HistoryEntry>,
    titleTimelines: List<SavedTitleTimeline>,
    liveAgentTitles: Map<AgentKey, String>,
    query: String,
): List<HistoryRow> {
    val timelines = titleTimelines.associate { AgentKey(it.macId, it.agentKey) to it.changes }
    fun String?.matches() = this?.contains(query, ignoreCase = true) == true
    // LocalStore applies the 90-day and 500-entry retention limits on write and prunes on read.
    return history.mapNotNull { entry ->
        val request = entry.request
        val key = request.agentKey?.let { AgentKey(entry.macId, it) }
        val changes = timelines[key].orEmpty()
        val title = key?.let(liveAgentTitles::get) ?: changes.lastOrNull()?.title ?: request.sessionTitle
        val former = if (query.isBlank()) null else
            (changes.asReversed().map { it.title } + listOfNotNull(request.sessionTitle))
                .firstOrNull { it != title && it.matches() }
        val row = HistoryRow(entry, key, title, changes, former)
        row.takeIf {
            query.isBlank() || former != null || title.matches() || row.message.matches() ||
                entry.macName.matches() || request.project.name.matches() || entry.by.matches() ||
                context.getString(entry.outcomeLabel).matches() || request.agent.label.matches() || request.confirm?.title.matches() ||
                request.confirm?.detail?.summary.matches() || entry.confirmChoice.matches() || entry.confirmInput.matches() ||
                request.ask?.questions?.any { q -> q.text.matches() || q.options.any { it.text.matches() } } == true ||
                entry.answers.any { it.text.matches() } || entry.annotations.any { it.note.matches() || it.quote.matches() }
        }
    }
}

@Composable
fun HistoryScreen(
    controller: AppController,
    state: EngineState,
    onOpenAgent: (AgentKey) -> Unit,
    onEditSessionMark: (macId: String, agentKey: String, title: String?) -> Unit,
    isExpanded: Boolean = false,
    popToRootTick: Int = 0,
    compactBottomBar: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var query by rememberSaveable(backend) { mutableStateOf("") }
    var selected by rememberSaveable(backend) { mutableStateOf<String?>(null) }
    var error by remember(backend) { mutableStateOf<String?>(null) }
    val filter = query.trim()
    // Project only non-blank agent titles so unrelated agent activity ticks do not re-scan up to 500 history items.
    val liveTitles = remember(state.agents) {
        buildMap {
            state.agents.forEach { (macId, map) ->
                map.forEach { (agentKey, agent) ->
                    if (agent.title.isNotBlank()) put(AgentKey(macId, agentKey), agent.title)
                }
            }
        }
    }
    var stableLiveTitles by remember { mutableStateOf(liveTitles) }
    if (stableLiveTitles != liveTitles) stableLiveTitles = liveTitles
    val rows = remember(state.history, state.titleTimelines, stableLiveTitles, filter, LocalConfiguration.current) {
        historyRows(context, state.history, state.titleTimelines, stableLiveTitles, filter)
    }
    val row = remember(rows, selected) { rows.find { it.entry.id == selected } }
    var clearAll by remember(backend) { mutableStateOf(false) }
    var deleteId by remember(backend) { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()
    LaunchedEffect(popToRootTick) { if (popToRootTick > 0) selected = null }
    BackHandler(row != null) { selected = null }

    val reduceMotion = AskHumanMotion.reduceMotion()
    val list: @Composable () -> Unit = {
        HistoryList(
            state, rows, listState, query, selected,
            search = { query = it; selected = null },
            open = { selected = it }, clear = { clearAll = true }, delete = { deleteId = it },
        )
    }
    val detail: @Composable (HistoryRow, Boolean) -> Unit = { item, active ->
        HistoryDetail(controller, state, item, active, onOpenAgent, onEditSessionMark,
            back = { selected = null }, delete = { deleteId = item.entry.id })
    }
    Column(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        error?.let { Text(it, Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
        if (isExpanded) {
            Row(Modifier.fillMaxSize()) {
                Box(Modifier.weight(0.42f)) { list() }
                VerticalDivider()
                Box(Modifier.weight(0.58f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                    if (row != null) key(row.entry.id) { detail(row, true) }
                    else Text(
                        stringResource(R.string.history_select_placeholder), Modifier.padding(24.dp),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else {
            val activeHistoryId = row?.entry?.id
            val historyStack = remember(activeHistoryId) {
                if (activeHistoryId != null) listOf<Any>(HISTORY_ROOT_KEY, activeHistoryId)
                else listOf<Any>(HISTORY_ROOT_KEY)
            }
            PushPopHost(
                stack = historyStack,
                reduceMotion = reduceMotion,
                modifier = Modifier.fillMaxSize(),
            ) { route, isActive ->
                if (route == HISTORY_ROOT_KEY) {
                    TabRoot(compactBottomBar, content = list)
                } else {
                    val itemId = route as String
                    val liveRow = rows.find { it.entry.id == itemId }
                    var cachedRow by remember(itemId) { mutableStateOf(liveRow) }
                    if (liveRow != null) cachedRow = liveRow
                    cachedRow?.let { detail(it, isActive) }
                }
            }
        }
    }
    val target = deleteId
    if (clearAll || target != null) {
        fun dismiss() {
            clearAll = false
            deleteId = null
        }
        AlertDialog(
            onDismissRequest = ::dismiss,
            title = { Text(stringResource(if (target == null) R.string.history_clear_title else R.string.history_delete_title)) },
            text = { Text(stringResource(if (target == null) R.string.history_clear_body else R.string.history_delete_body)) },
            confirmButton = {
                TextButton(onClick = {
                    dismiss()
                    error = null
                    scope.launch {
                        try {
                            if (target == null) backend.clearLocalHistory() else backend.deleteLocalHistory(target)
                            if (target == null || target == selected) selected = null
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            error = e.message ?: context.getString(R.string.error_action_failed)
                        }
                    }
                }) {
                    Text(stringResource(if (target == null) R.string.action_clear_all else R.string.action_delete),
                        color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = ::dismiss) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

@Composable
private fun HistoryList(
    state: EngineState, rows: List<HistoryRow>, scroll: LazyListState, query: String, selection: String?,
    search: (String) -> Unit, open: (String) -> Unit, clear: () -> Unit, delete: (String) -> Unit,
) {
    val focusManager = LocalFocusManager.current
    var menu by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        CalmTopBar(
            title = { Text(stringResource(R.string.tab_history), style = MaterialTheme.typography.titleLarge) },
            actions = {
                if (state.history.isNotEmpty() || state.titleTimelines.isNotEmpty()) Box {
                    IconButton(onClick = { menu = true }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.action_more)) }
                    DropdownMenu(menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.action_clear_all), color = MaterialTheme.colorScheme.error) },
                            leadingIcon = { Icon(Icons.Rounded.Delete, null, tint = MaterialTheme.colorScheme.error) },
                            onClick = { menu = false; clear() },
                        )
                    }
                }
            },
        )
        if (state.history.isNotEmpty()) TonalSearchField(
            query, search, placeholder = stringResource(R.string.history_search_placeholder),
            modifier = Modifier.padding(horizontal = 12.dp).padding(bottom = 10.dp),
            onSearch = { focusManager.clearFocus() },
        )
        if (rows.isEmpty()) {
            val empty = state.history.isEmpty()
            CalmEmptyState(
                Icons.Rounded.History, stringResource(if (empty) R.string.history_empty else R.string.history_no_matches),
                Modifier.weight(1f),
                body = if (empty) stringResource(R.string.history_retention_notice) else null,
            )
        } else {
            LazyColumn(
                Modifier.fillMaxSize(), state = scroll,
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
            ) {
                itemsIndexed(rows, key = { _, item -> item.entry.id }, contentType = { _, _ -> "historyRow" }) { index, item ->
                    val id = item.entry.id
                    val picked = selection == id
                    GroupedLazyRow(
                        index = index,
                        count = rows.size,
                        modifier = Modifier.animateItem(),
                        containerColor = if (picked) MaterialTheme.colorScheme.primaryContainer
                        else MaterialTheme.colorScheme.surfaceContainerLowest,
                        dividerLeadingInset = 60.dp,
                    ) {
                        HistoryListRow(item, state, picked, { open(id) }, { delete(id) })
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HistoryListRow(item: HistoryRow, state: EngineState, picked: Boolean, open: () -> Unit, delete: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val surface = if (picked) colors.primaryContainer else colors.surfaceContainerLowest
    val mark = item.key?.let { state.macs[it.macId]?.marks?.get(it.agentKey) }
    val haptics = LocalHapticFeedback.current
    val onDelete by rememberUpdatedState(delete)
    val swipe = rememberSwipeToDismissBoxState(confirmValueChange = { value ->
        if (value == SwipeToDismissBoxValue.EndToStart) {
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
            onDelete()
        }
        false
    })
    SwipeToDismissBox(
        state = swipe, enableDismissFromStartToEnd = false,
        backgroundContent = {
            if (swipe.dismissDirection == SwipeToDismissBoxValue.EndToStart) {
                Box(
                    Modifier.fillMaxSize().background(colors.error).padding(horizontal = 20.dp),
                    contentAlignment = Alignment.CenterEnd,
                ) {
                    Icon(Icons.Rounded.Delete, stringResource(R.string.action_delete), tint = colors.onError)
                }
            } else {
                Box(Modifier.fillMaxSize())
            }
        },
    ) {
        Row(
            Modifier.fillMaxWidth().background(surface).semantics { selected = picked }
                .clickable(onClick = open).padding(horizontal = 14.dp, vertical = 11.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            SessionAvatarWithMark(item.entry.request.agent.kind, mark, size = 36.dp, showLabel = false, cutoutColor = surface)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(item.heading, Modifier.weight(1f).alignByBaseline(), style = MaterialTheme.typography.titleMedium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    SessionMarkLabel(mark, Modifier.widthIn(max = 80.dp).alignByBaseline())
                    RelativeTimeText(item.entry.finishedAtMs, Modifier.alignByBaseline(), style = MaterialTheme.typography.labelSmall)
                }
                item.former?.let {
                    Text(stringResource(R.string.history_former_title, it), style = MaterialTheme.typography.labelMedium,
                        color = colors.tertiary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                val preview = item.entry.request.confirm?.let {
                    it.detail.summary.ifBlank { it.detail.bodyMd }
                } ?: item.message
                if (preview.isNotBlank()) {
                    val summaryLine = remember(preview) { PreviewLine.make(preview) }
                    Text(summaryLine, style = MaterialTheme.typography.bodyMedium,
                        maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutcomeLabel(item.entry)
                    item.entry.request.ask?.takeIf { it.isNote }?.let { NoteBadge(it.awayReport, compact = true) }
                    Text(metadata(item.entry), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

private fun metadata(entry: HistoryEntry) = listOfNotNull(entry.request.project.name, entry.macName, entry.by)
    .filter(String::isNotBlank).joinToString(" · ")

@Composable
private fun OutcomeLabel(entry: HistoryEntry) {
    val tint = when {
        entry.isNoteReceivedOnly -> AskHumanColors.notePalette(awayReport = false).ink
        entry.outcome == HistoryOutcome.ANSWERED -> AskHumanColors.successForeground(isSystemInDarkTheme())
        entry.outcome == HistoryOutcome.ANSWERED_ELSEWHERE -> MaterialTheme.colorScheme.primary
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Text(stringResource(entry.outcomeLabel), style = MaterialTheme.typography.labelMedium, color = tint)
}

@Composable
private fun HistoryIdentity(item: HistoryRow, state: EngineState, showInfo: () -> Unit) {
    val mark = item.key?.let { state.macs[it.macId]?.marks?.get(it.agentKey) }
    Row(
        Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.request_session_info), onClick = showInfo)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        SessionAvatarWithMark(item.entry.request.agent.kind, mark, size = 42.dp, showLabel = false,
            cutoutColor = MaterialTheme.colorScheme.background)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(item.heading, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.titleMedium,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                SessionMarkLabel(mark)
            }
            Text(metadata(item.entry), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutcomeLabel(item.entry)
                Text(date(item.entry.finishedAtMs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Icon(Icons.Outlined.Info, null, Modifier.size(19.dp), MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

private fun AttachmentAnnotationTarget.caption(context: Context): String = when (this) {
    is AttachmentAnnotationTarget.Attachment -> name ?: path ?: context.getString(R.string.history_attachment)
    is AttachmentAnnotationTarget.LinkedFile -> name ?: path
    is AttachmentAnnotationTarget.ReplyImage -> filename ?: context.getString(R.string.history_reply_image)
    is AttachmentAnnotationTarget.InlineHtml -> label ?: context.getString(R.string.history_html_block, blockIndex + 1)
}

@Composable
private fun ResponseCard(content: @Composable ColumnScope.() -> Unit) {
    GroupedListCard {
        SelectionContainer {
            Column(
                Modifier.fillMaxWidth().padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp), content = content,
            )
        }
    }
}

@Composable
private fun OptionRow(label: String, checked: Boolean) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().semantics { selected = checked }, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(
            if (checked) Icons.Rounded.CheckCircle else Icons.Rounded.RadioButtonUnchecked, null,
            Modifier.size(20.dp), if (checked) colors.primary else colors.outlineVariant,
        )
        FindText(
            label, style = if (checked) MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyMedium,
            color = if (checked) colors.onSurface else colors.onSurfaceVariant,
        )
    }
}

@Composable
private fun AnswerBody(
    answer: AnswerItem, exchange: SessionExchange?, browser: AttachmentBrowser,
    annotations: List<SessionAttachmentAnnotation>,
) {
    answer.text?.takeIf(String::isNotBlank)?.let {
        SoftDivider()
        FindText(it, style = MaterialTheme.typography.bodyLarge)
    }
    // Only the Mac's exchange contains downloadable asset references for replies.
    val pictures = exchange?.qs?.getOrNull(answer.q)?.pictures.orEmpty()
    AssetList(pictures, browser, readOnly = true, annotations = annotations)
    val missing = answer.images.size - pictures.size
    if (missing > 0) FindText(stringResource(R.string.content_image_count, missing))
    if (answer.files.isNotEmpty()) FindText(stringResource(R.string.content_file_count, answer.files.size))
}

@Composable
private fun Responses(
    entry: HistoryEntry, exchange: SessionExchange?, browser: AttachmentBrowser, mac: MacRuntimeState,
    inlineRefs: List<InlineAssetRef>, refs: List<RefView>,
    annotations: List<SessionAttachmentAnnotation>,
) {
    val ask = entry.request.ask
    entry.request.confirm?.let { confirm ->
        val summary = confirm.detail.distinctSummary
        val body = confirm.detail.trimmedBody
        GroupedListCard {
            Column(
                Modifier.fillMaxWidth().padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                SelectionContainer {
                    FindText(confirm.title, style = MaterialTheme.typography.titleMedium)
                }
                if (summary != null) {
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            stringResource(R.string.confirm_reason_label),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        SelectionContainer {
                            InlineMarkdownText(
                                source = summary,
                                browser = browser,
                                mac = mac,
                                inlineAssets = inlineRefs,
                                refs = refs,
                                readOnly = true,
                                style = MaterialTheme.typography.bodyLarge,
                            )
                        }
                    }
                }
                if (body.isNotEmpty()) {
                    RequestMarkdown(body, browser, mac, inlineRefs, refs, readOnly = true)
                }
                if (confirm.context.isNotEmpty()) {
                    SoftDivider()
                    SelectionContainer {
                        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            confirm.context.forEach { FindText("${it.label} · ${it.value}") }
                        }
                    }
                }
                SelectionContainer {
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        confirm.choices.forEach { choice ->
                            OptionRow(
                                listOf(choice.label, choice.description).filter(String::isNotBlank).joinToString(" · "),
                                choice.label == entry.confirmChoice,
                            )
                        }
                        if (entry.confirmChoice != null || entry.confirmInput != null) {
                            SoftDivider()
                            FindText(stringResource(R.string.history_decision), style = MaterialTheme.typography.labelLarge)
                            entry.confirmChoice?.let { FindText(it) }
                            entry.confirmInput?.let { FindText(it) }
                        }
                    }
                }
            }
        }
    }
    val questions = ask?.takeUnless { it.isNote }?.questions.orEmpty()
    questions.forEachIndexed { index, question ->
        val answer = entry.answers.find { it.q == index }
        val remotePictures = exchange?.qs?.getOrNull(index)?.pictures.orEmpty()
        ResponseCard {
            if (questions.size > 1) Text(
                "${stringResource(R.string.inbox_kind_question)} ${index + 1}",
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (ask?.isDirectAsk != true) {
                if (ask?.isMarkdown != false) {
                    InlineMarkdownText(
                        source = question.text,
                        browser = browser,
                        mac = mac,
                        inlineAssets = inlineRefs,
                        refs = refs,
                        readOnly = true,
                        style = MaterialTheme.typography.titleMedium,
                    )
                } else {
                    FindText(question.text, style = MaterialTheme.typography.titleMedium)
                }
            }
            question.options.forEachIndexed { optionIndex, option ->
                OptionRow(option.text, optionIndex in answer?.sel.orEmpty())
            }
            if (answer != null) {
                answer.sel.filter { it !in question.options.indices }.forEach {
                    OptionRow(stringResource(R.string.history_option, it + 1), true)
                }
                AnswerBody(answer, exchange, browser, annotations)
            } else if (remotePictures.isNotEmpty()) {
                // Requests answered on another device still carry reply pictures via the Mac's session exchange.
                AssetList(remotePictures, browser, readOnly = true, annotations = annotations)
            }
        }
    }
    val note = ask?.isNote == true
    if (entry.isNoteReceivedOnly) {
        NoteReceivedChip()
    }
    entry.answers.filter { it.q !in questions.indices }.forEach { answer ->
        // A receipt alone contains a synthetic selection.
        if (note && answer.text.isNullOrBlank() && answer.images.isEmpty() && answer.files.isEmpty()) return@forEach
        ResponseCard {
            Text(
                if (note) stringResource(R.string.note_reply)
                else stringResource(R.string.history_answer_number, answer.q + 1),
                style = MaterialTheme.typography.titleSmall,
            )
            if (!note) answer.sel.forEach { OptionRow(stringResource(R.string.history_option, it + 1), true) }
            AnswerBody(answer, exchange, browser, annotations)
        }
    }
    if (entry.annotations.isNotEmpty()) ResponseCard {
        Text(stringResource(R.string.annotations_title_count, entry.annotations.size), style = MaterialTheme.typography.titleSmall)
        entry.annotations.forEachIndexed { index, item -> AnnotationRow(index + 1, "“${item.quote}”", item.note) }
    }
    val context = LocalContext.current
    entry.attachmentAnnotations.forEach { group ->
        ResponseCard {
            FindText(group.target.caption(context), style = MaterialTheme.typography.titleSmall)
            when (group) {
                is AttachmentAnnotationGroup.Text -> group.entries.forEachIndexed { index, item ->
                    AnnotationRow(index + 1, "“${item.quote}”", item.note)
                }
                is AttachmentAnnotationGroup.Image -> group.marks.forEach { ImageAnnotation(it) }
                is AttachmentAnnotationGroup.Html -> group.entries.forEach { HtmlAnnotation(it) }
            }
        }
    }
    if (entry.attachmentAnnotations.isEmpty()) exchange?.attachmentAnnotations?.forEach { group ->
        ResponseCard {
            FindText(group.name, style = MaterialTheme.typography.titleSmall)
            group.entries.forEachIndexed { index, item -> AnnotationRow(index + 1, "“${item.quote}”", item.note) }
            group.marks.forEach { ImageAnnotation(it) }
            group.htmlEntries.forEach { HtmlAnnotation(it) }
        }
    }
}

@Composable
private fun ImageAnnotation(mark: ImageMark) {
    val label = when (mark.geometry) {
        is ImageMarkGeometry.Arrow -> R.string.annotation_arrow
        is ImageMarkGeometry.Box -> R.string.annotation_box
        is ImageMarkGeometry.Pin -> R.string.annotation_pin
    }
    AnnotationRow(mark.number, stringResource(label), mark.note)
}

@Composable
private fun HtmlAnnotation(item: HtmlAnnotationEntry) {
    val caption = when (item) {
        is HtmlAnnotationEntry.Text -> "“${item.quote}”"
        is HtmlAnnotationEntry.Element -> item.label
        is HtmlAnnotationEntry.Area -> item.container ?: stringResource(R.string.history_area)
    }
    AnnotationRow(item.number, caption, item.note)
}

@Composable
private fun AnnotationRow(number: Int, caption: String, note: String?) {
    val purple = if (isSystemInDarkTheme()) Color(0xFFC4AEFF) else Color(0xFF7142B7)
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(
            Modifier.background(purple, CircleShape).sizeIn(minWidth = 22.dp, minHeight = 22.dp).padding(horizontal = 5.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(number.toString(), style = MaterialTheme.typography.labelSmall, color = if (isSystemInDarkTheme()) Color.Black else Color.White)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            FindText(caption, style = MaterialTheme.typography.bodySmall, color = purple)
            if (!note.isNullOrBlank()) FindText(note, style = MaterialTheme.typography.bodyLarge)
        }
    }
}

@Composable
private fun HistoryDetail(
    controller: AppController, state: EngineState, row: HistoryRow, active: Boolean, onOpenAgent: (AgentKey) -> Unit,
    onEdit: (String, String, String?) -> Unit, back: () -> Unit, delete: () -> Unit,
) {
    val entry = row.entry
    val request = entry.request
    val pages = state.sessionHistory[row.key].orEmpty()
    val exchange = state.historyExchanges[RequestKey(entry.macId, request.id)]
        ?: pages.firstNotNullOfOrNull { page -> page.items.find { it.id == request.id } }
    val inlineRefs = exchange?.inlineAssets?.ifEmpty { null } ?: request.inlineAssets
    val refs = exchange?.refs?.ifEmpty { null } ?: request.refs
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val search = remember { PageSearch() }
    val owner = state.macs[entry.macId]
    val mac = owner ?: MacRuntimeState(entry.macId, entry.macName)
    val liveByHistoryId = remember(exchange, request) {
        if (exchange == null) emptyMap() else buildMap {
            val liveImages = request.ask?.message?.files.orEmpty().filter { it.isRasterImage }
            exchange.pictures.forEachIndexed { index, pic ->
                liveImages.getOrNull(index)?.let { put(pic.assetId, it) }
            }
            for (inlineRef in exchange.inlineAssets) {
                val histAsset = inlineRef.asset ?: continue
                val liveAsset = request.inlineAssets.find { it.refKeys.any(inlineRef.refKeys::contains) }?.asset
                if (liveAsset != null) put(histAsset.assetId, liveAsset)
            }
        }
    }
    val historyIdByLiveId = remember(liveByHistoryId) {
        liveByHistoryId.entries.associate { (histId, live) -> live.assetId to histId }
    }
    val imageAnnotations = remember(exchange, entry.attachmentAnnotations, historyIdByLiveId) {
        exchange?.attachmentAnnotations?.takeIf { it.isNotEmpty() }
            ?: entry.attachmentAnnotations.mapNotNull { group ->
                val imageGroup = group as? AttachmentAnnotationGroup.Image ?: return@mapNotNull null
                val attachmentTarget = imageGroup.target as? AttachmentAnnotationTarget.Attachment ?: return@mapNotNull null
                val resolvedId = attachmentTarget.assetId?.let { historyIdByLiveId[it] ?: it }
                SessionAttachmentAnnotation(
                    kind = "image",
                    name = attachmentTarget.name ?: attachmentTarget.path.orEmpty(),
                    pictureId = resolvedId,
                    marks = imageGroup.marks,
                )
            }
    }
    val marksByAssetId by rememberUpdatedState(
        imageAnnotations.mapNotNull { g -> g.pictureId?.let { it to g.marks } }.toMap(),
    )
    val liveFallbackLookup by rememberUpdatedState(liveByHistoryId)
    val openAgent by rememberUpdatedState(onOpenAgent)
    val browser = remember(backend, entry.macId, request) {
        val editor = RequestEditor(controller, RequestKey(entry.macId, request.id), context.applicationContext, Draft())
        AttachmentBrowser(
            editor, request, scope,
            onOpenTodo = { controller.postDeepLink(DeepLinkTarget.Todo(it, entry.macId)) },
            onOpenAgent = { openAgent(it) },
            editable = { false }, historyRequestId = request.id, historyMarks = { marksByAssetId },
            historyLiveFallback = { liveFallbackLookup[it] },
        )
    }
    var info by remember { mutableStateOf(false) }
    BackHandler(active && search.visible, onBack = search::close)

    val canFetch = owner?.online == true && owner.caps.sessionHistory && !owner.syncDeferred
    LaunchedEffect(backend, entry.macId, request.id, canFetch) {
        if (!canFetch || exchange != null) return@LaunchedEffect
        try {
            backend.fetchHistoryExchange(entry.macId, request.id)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // The local entry remains readable if the Mac disconnects.
        }
    }

    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding()) {
        CalmTopBar(
            title = {
                Text(row.heading, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            },
            navigationIcon = {
                IconButton(onClick = back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
            },
            actions = {
                IconButton(onClick = { search.visible = true }) { Icon(Icons.Rounded.Search, stringResource(R.string.action_find)) }
                IconButton(onClick = delete) { Icon(Icons.Rounded.Delete, stringResource(R.string.action_delete)) }
            },
        )
        PageFindBar(search)
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            HistoryIdentity(row, state) { info = true }
            if (request.truncated) Text(stringResource(R.string.request_truncated_notice),
                Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.bodySmall)
            val ask = request.ask
            val confirm = request.confirm
            val message = if (confirm != null && ask == null) "" else ask?.messageAreaText?.ifBlank { null }
                ?: row.message.ifBlank { exchange?.message.orEmpty() }
            val renderedInlineMarkdown = (message.isNotBlank() && ask?.isMarkdown != false)
                || (confirm != null && confirm.detail.trimmedBody.isNotEmpty())
            val files = ask?.message?.files.orEmpty()
            val (basePictures, remainingFiles) = if (exchange == null) {
                files.partition { it.isRasterImage }
            } else {
                // The Mac assigns history IDs to the first raster images, in attachment order.
                var slot = 0
                exchange.pictures to files.filterNot { it.isRasterImage && slot++ < exchange.pictures.size }
            }
            val orphanedInlineImages = if (renderedInlineMarkdown) emptyList() else {
                inlineRefs.mapNotNull { it.asset }.filter { it.isRasterImage }
            }
            val pictures = (basePictures + orphanedInlineImages).distinctBy { it.assetId }
            val cachedIds by produceState(emptySet<String>(), entry.macId, remainingFiles) {
                value = if (remainingFiles.isEmpty()) emptySet() else withContext(Dispatchers.IO) {
                    remainingFiles.filter { file ->
                        controller.localStore.asset(AssetKey(entry.macId, file.assetId, null), file.sha256) != null
                    }.map { it.assetId }.toSet()
                }
            }
            CompositionLocalProvider(LocalPageSearch provides search) {
                if (message.isNotBlank() || ask?.isNote == true || pictures.isNotEmpty() || remainingFiles.isNotEmpty()) {
                    val notePalette = if (ask?.isNote == true) AskHumanColors.notePalette(ask.awayReport) else null
                    RequestMessageSurface(notePalette = notePalette) {
                        if (ask?.isNote == true) NoteBadge(ask.awayReport)
                        if (message.isNotBlank()) {
                            if (ask?.isMarkdown == false) {
                                SelectionContainer { FindText(message, style = MaterialTheme.typography.bodyLarge) }
                            } else {
                                RequestMarkdown(message, browser, mac, inlineRefs, refs, readOnly = true)
                            }
                        }
                        AssetList(pictures, browser, readOnly = true, annotations = imageAnnotations)
                        if (remainingFiles.isNotEmpty()) {
                            remainingFiles.forEach { file ->
                                val isCached = file.assetId in cachedIds
                                val doc = Document(file.name, asset = file)
                                RequestAttachmentTile(
                                    doc,
                                    bytes = if (isCached) file.size.toLong() else null,
                                    subtitle = null,
                                    enabled = isCached,
                                ) { browser.open(doc) }
                            }
                            if (remainingFiles.any { it.assetId !in cachedIds }) {
                                Text(stringResource(R.string.history_only_filenames_kept),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Responses(entry, exchange, browser, mac, inlineRefs, refs, imageAnnotations)
                }
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
    AttachmentDialogs(browser, mac)
    if (info) HistoryInfoSheet(backend, row, owner, onOpenAgent, onEdit) { info = false }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HistoryInfoSheet(
    backend: RemoteBackend, row: HistoryRow, mac: MacRuntimeState?, openAgent: (AgentKey) -> Unit,
    edit: (String, String, String?) -> Unit, dismiss: () -> Unit,
) {
    val request = row.entry.request
    val key = row.key
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(key, mac?.online, mac?.caps?.sessionHistory) {
        if (key != null && mac?.online == true && mac.caps.sessionHistory) {
            try {
                backend.fetchSessionTitleHistory(key.macId, key.agentKey)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                error = e.message
            }
        }
    }
    ModalBottomSheet(
        onDismissRequest = dismiss,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().imePadding().verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(row.heading, style = MaterialTheme.typography.titleLarge)
            GroupedListCard {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("${mac?.displayName ?: row.entry.macName} · ${request.agent.label} · ${request.project.name}")
                    request.sessionInfo?.let {
                        val speed = when (it.speed) {
                            TaskSpeed.FAST -> stringResource(R.string.history_speed_fast)
                            TaskSpeed.STANDARD -> stringResource(R.string.history_speed_standard)
                            null -> null
                        }
                        val details = listOfNotNull(it.model, it.reasoning, speed, it.workspace).joinToString(" · ")
                        if (details.isNotBlank()) Text(details, style = MaterialTheme.typography.bodyMedium)
                        it.context?.let { usage -> Text(stringResource(R.string.history_context_remaining, usage.remainingPercent)) }
                    }
                }
            }
            if (key != null) {
                GroupedListCard {
                    TextButton(onClick = { dismiss(); openAgent(key) }, modifier = Modifier.fillMaxWidth()) {
                        Text(stringResource(R.string.history_open_agent))
                    }
                    GroupedListDivider()
                    TextButton(onClick = { dismiss(); edit(key.macId, key.agentKey, row.title) }, modifier = Modifier.fillMaxWidth()) {
                        Text(stringResource(R.string.inbox_edit_mark))
                    }
                }
                CalmSectionTitle(stringResource(R.string.session_info_title_history))
                error?.let { Text(it, Modifier.padding(horizontal = 6.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
                if (mac?.online != true) Text(stringResource(R.string.history_offline_titles), Modifier.padding(horizontal = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                else if (!mac.caps.sessionHistory) Text(stringResource(R.string.history_update_titles), Modifier.padding(horizontal = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (row.changes.isEmpty()) Text(stringResource(R.string.history_no_titles), Modifier.padding(horizontal = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                else GroupedListCard {
                    row.changes.asReversed().forEachIndexed { i, change ->
                        if (i > 0) GroupedListDivider()
                        Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                            Text(change.title)
                            val current = if (i == 0 && change.title == row.title) stringResource(R.string.history_current) else null
                            val source = when (change.src) {
                                "agent" -> stringResource(R.string.session_info_agent)
                                "manual", "user" -> stringResource(R.string.history_manual)
                                "auto" -> stringResource(R.string.history_auto)
                                "backfill" -> stringResource(R.string.history_backfill)
                                else -> change.src
                            }
                            Text(listOfNotNull(date(change.t), source, current).joinToString(" · "),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
        }
    }
}
