package com.naituw.humaninloop.android.ui.history

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import coil.compose.AsyncImage
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.DeepLinkTarget
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SessionMarkLabel
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalSearchField
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.request.AttachmentBrowser
import com.naituw.humaninloop.android.ui.request.AttachmentDialogs
import com.naituw.humaninloop.android.ui.request.LocalPageSearch
import com.naituw.humaninloop.android.ui.request.PageFindBar
import com.naituw.humaninloop.android.ui.request.PageSearch
import com.naituw.humaninloop.android.ui.request.RequestEditor
import com.naituw.humaninloop.android.ui.request.RequestMarkdown
import com.naituw.humaninloop.android.ui.request.highlightMatches
import com.naituw.humaninloop.android.ui.request.nativeMatches
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.engine.RequestKey
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.decodeBase64Url
import com.naituw.humaninloop.protocol.TaskSpeed
import com.naituw.humaninloop.store.Draft
import com.naituw.humaninloop.store.HistoryEntry
import com.naituw.humaninloop.store.HistoryOutcome
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import java.text.DateFormat
import java.util.Date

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

private val HistoryEntry.hasNoteReply get() = answers.any {
    !it.text.isNullOrBlank() || it.images.isNotEmpty() || it.files.isNotEmpty()
} || annotations.isNotEmpty() || attachmentAnnotations.isNotEmpty()

private val HistoryEntry.outcomeLabel get() = when (outcome) {
    HistoryOutcome.ANSWERED -> when {
        request.ask?.isNote != true -> R.string.history_outcome_answered
        hasNoteReply -> R.string.note_reply
        else -> R.string.action_received
    }
    HistoryOutcome.ANSWERED_ELSEWHERE -> R.string.history_outcome_elsewhere
    HistoryOutcome.CANCELLED -> R.string.history_outcome_cancelled
    HistoryOutcome.EXPIRED -> R.string.confirm_expired
    HistoryOutcome.DISMISSED -> R.string.history_outcome_dismissed
    HistoryOutcome.ENDED -> R.string.agents_phase_ended
}

private fun historyRows(context: Context, state: EngineState, query: String): List<HistoryRow> {
    val timelines = state.titleTimelines.associate { AgentKey(it.macId, it.agentKey) to it.changes }
    fun String?.matches() = this?.contains(query, ignoreCase = true) == true
    // LocalStore applies the 90-day and 500-entry retention limits on write and prunes on read.
    return state.history.mapNotNull { entry ->
        val request = entry.request
        val key = request.agentKey?.let { AgentKey(entry.macId, it) }
        val changes = timelines[key].orEmpty()
        val title = state.agents[entry.macId]?.get(request.agentKey)?.title?.takeIf(String::isNotBlank)
            ?: changes.lastOrNull()?.title ?: request.sessionTitle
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
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var query by rememberSaveable(backend) { mutableStateOf("") }
    var selected by rememberSaveable(backend) { mutableStateOf<String?>(null) }
    var error by remember(backend) { mutableStateOf<String?>(null) }
    val filter = query.trim()
    val rows = remember(state.history, state.titleTimelines, state.agents, filter, LocalConfiguration.current) {
        historyRows(context, state, filter)
    }
    val row = rows.find { it.entry.id == selected }
    var clearAll by remember(backend) { mutableStateOf(false) }
    var deleteId by remember(backend) { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()
    BackHandler(row != null) { selected = null }

    Column(modifier.fillMaxSize()) {
        error?.let { Text(it, Modifier.padding(horizontal = 16.dp), color = MaterialTheme.colorScheme.error) }
        Row(Modifier.fillMaxSize()) {
            if (isExpanded || row == null) {
                Column(Modifier.weight(0.42f).fillMaxHeight().padding(horizontal = 16.dp)) {
                    Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.tab_history), Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
                        TextButton(
                            onClick = { clearAll = true },
                            enabled = state.history.isNotEmpty() || state.titleTimelines.isNotEmpty(),
                            colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                        ) {
                            Text(stringResource(R.string.action_clear_all))
                        }
                    }
                    TonalSearchField(query, { query = it; selected = null }, placeholder = stringResource(R.string.history_search_placeholder))
                    Text(stringResource(R.string.history_retention_notice), Modifier.padding(horizontal = 4.dp, vertical = 12.dp),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    LazyColumn(
                        state = listState,
                        contentPadding = PaddingValues(bottom = 24.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        if (rows.isEmpty()) item { Text(if (filter.isBlank()) stringResource(R.string.history_empty) else stringResource(R.string.history_no_matches)) }
                        items(rows, key = { it.entry.id }) { item ->
                            TonalCard(selected = item.entry.id == selected, onClick = { selected = item.entry.id }) {
                                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                    HistoryIdentity(item, state)
                                    item.former?.let {
                                        Surface(shape = CircleShape, color = MaterialTheme.colorScheme.tertiaryContainer) {
                                            Text(stringResource(R.string.history_former_title, it),
                                                Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                                                style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                    val preview = item.message.ifBlank { item.entry.request.confirm?.detail?.summary.orEmpty() }
                                    if (preview.isNotBlank()) {
                                        Text(PreviewLine.make(preview), style = MaterialTheme.typography.bodyMedium,
                                            maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    }
                                    HistoryOutcomeRow(item.entry, relative = true)
                                }
                            }
                        }
                    }
                }
            }
            if (isExpanded) VerticalDivider()
            if (row != null) key(row.entry.id) {
                Column(Modifier.weight(0.58f).fillMaxHeight().padding(horizontal = 16.dp)) {
                    HistoryDetail(controller, state, row, onOpenAgent, onEditSessionMark,
                        back = { selected = null }, delete = { deleteId = row.entry.id })
                }
            } else if (isExpanded) {
                Box(Modifier.weight(0.58f).fillMaxHeight().padding(24.dp), contentAlignment = Alignment.Center) {
                    Text(stringResource(R.string.history_select_placeholder), style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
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
                            selected = null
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
private fun HistoryIdentity(item: HistoryRow, state: EngineState) {
    val mark = item.key?.let { state.macs[it.macId]?.marks?.get(it.agentKey) }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        SessionAvatarWithMark(item.entry.request.agent.kind, mark, size = 42.dp, showLabel = false)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(item.heading, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            SessionMarkLabel(mark)
            Text(
                listOfNotNull(item.entry.request.project.name, item.entry.macName, item.entry.by).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HistoryOutcomeRow(entry: HistoryEntry, relative: Boolean) {
    val colors = MaterialTheme.colorScheme
    val tint = when (entry.outcome) {
        HistoryOutcome.ANSWERED -> AskHumanColors.successForeground(isSystemInDarkTheme())
        HistoryOutcome.ANSWERED_ELSEWHERE -> colors.primary
        else -> colors.onSurfaceVariant
    }
    FlowRow(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Surface(shape = CircleShape, color = tint.copy(alpha = 0.12f), contentColor = tint) {
            Text(
                stringResource(entry.outcomeLabel),
                Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                style = MaterialTheme.typography.labelMedium,
            )
        }
        if (relative) RelativeTimeText(entry.finishedAtMs, Modifier.padding(vertical = 4.dp))
        else Text(date(entry.finishedAtMs), Modifier.padding(vertical = 4.dp), style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant)
    }
}

private fun AttachmentAnnotationTarget.caption(context: Context): String = when (this) {
    is AttachmentAnnotationTarget.Attachment -> name ?: path ?: context.getString(R.string.history_attachment)
    is AttachmentAnnotationTarget.LinkedFile -> name ?: path
    is AttachmentAnnotationTarget.ReplyImage -> filename ?: context.getString(R.string.history_reply_image)
    is AttachmentAnnotationTarget.InlineHtml -> label ?: context.getString(R.string.history_html_block, blockIndex + 1)
}

private fun HistoryEntry.responses(context: Context) = buildAnnotatedString {
    fun heading(value: String) {
        if (length > 0) append("\n")
        withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { appendLine(value) }
    }
    request.confirm?.let { confirm ->
        heading(confirm.title)
        appendLine(confirm.detail.summary)
        confirm.context.forEach { appendLine("${it.label} · ${it.value}") }
        confirm.choices.forEach { appendLine("• ${it.label}  ${it.description}") }
        confirmChoice?.let {
            heading(context.getString(R.string.history_decision))
            appendLine(it)
        }
        confirmInput?.let { appendLine(it) }
    }
    val note = request.ask?.isNote == true
    if (!note) request.ask?.questions?.forEachIndexed { index, question ->
        heading(question.text)
        val selections = answers.find { it.q == index }?.sel.orEmpty()
        question.options.forEachIndexed { i, option ->
            appendLine((if (i in selections) "✓ " else "• ") + option.text)
        }
    }
    if (note && hasNoteReply) heading(context.getString(R.string.note_reply))
    answers.forEach { answer ->
        if (!note) {
            heading(if (answers.size == 1) context.getString(R.string.history_answer_heading)
                else context.getString(R.string.history_answer_number, answer.q + 1))
            val options = request.ask?.questions?.getOrNull(answer.q)?.options
            answer.sel.forEach { appendLine(options?.getOrNull(it)?.text ?: context.getString(R.string.history_option, it + 1)) }
        }
        answer.text?.let { appendLine(it) }
        if (answer.images.isNotEmpty()) appendLine(context.getString(R.string.content_image_count, answer.images.size))
        if (answer.files.isNotEmpty()) appendLine(context.getString(R.string.content_file_count, answer.files.size))
    }
    if (annotations.isNotEmpty()) heading(context.getString(R.string.annotations_title_count, annotations.size))
    annotations.forEach { appendLine("“${it.quote}”\n${it.note}") }
    attachmentAnnotations.forEach { group ->
        heading(group.target.caption(context))
        when (group) {
            is AttachmentAnnotationGroup.Text -> group.entries.forEach { appendLine("“${it.quote}”\n${it.note}") }
            is AttachmentAnnotationGroup.Image -> group.marks.forEach { appendLine("#${it.number}  ${it.note.orEmpty()}") }
            is AttachmentAnnotationGroup.Html -> group.entries.forEach {
                val caption = when (it) {
                    is HtmlAnnotationEntry.Text -> it.quote
                    is HtmlAnnotationEntry.Element -> it.label
                    is HtmlAnnotationEntry.Area -> it.container ?: context.getString(R.string.history_area)
                }
                appendLine("#${it.number}  $caption  ${it.note.orEmpty()}")
            }
        }
    }
    val files = request.ask?.message?.files.orEmpty()
    if (files.isNotEmpty()) heading(context.getString(R.string.history_attachments))
    files.forEach { appendLine(it.name) }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun SelectableHistoryText(text: AnnotatedString) {
    val (part, hits, active) = nativeMatches(text.text)
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    LaunchedEffect(active, hits, layout) {
        val offset = hits.getOrNull(active)?.first ?: return@LaunchedEffect
        val result = layout?.takeIf { it.layoutInput.text.text == text.text } ?: return@LaunchedEffect
        part.bring.bringIntoView(result.getBoundingBox(offset))
    }
    SelectionContainer {
        Text(highlightMatches(text, hits, active), Modifier.bringIntoViewRequester(part.bring), onTextLayout = { layout = it })
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HistoryDetail(
    controller: AppController, state: EngineState, row: HistoryRow, onOpenAgent: (AgentKey) -> Unit,
    onEdit: (String, String, String?) -> Unit, back: () -> Unit, delete: () -> Unit,
) {
    val entry = row.entry
    val request = entry.request
    val pages = state.sessionHistory[row.key].orEmpty()
    val exchange = pages.firstNotNullOfOrNull { page -> page.items.find { it.id == request.id } }
    val inlineRefs = exchange?.inlineAssets?.ifEmpty { null } ?: request.inlineAssets
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val search = remember { PageSearch() }
    val owner = state.macs[entry.macId]
    var info by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val responses = remember(entry, LocalConfiguration.current) { entry.responses(context) }
    BackHandler(search.visible, onBack = search::close)
    Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
        Text(stringResource(R.string.tab_history), Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
        IconButton(onClick = { search.visible = true }) { Icon(Icons.Rounded.Search, stringResource(R.string.action_find)) }
        IconButton(onClick = delete) { Icon(Icons.Rounded.Delete, stringResource(R.string.action_delete)) }
    }
    PageFindBar(search)
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        TonalSectionCard(contentPadding = 14.dp) {
            HistoryIdentity(row, state)
            HistoryOutcomeRow(entry, relative = false)
            row.key?.let { key ->
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilledTonalButton(onClick = { info = true }) { Text(stringResource(R.string.request_session_info)) }
                    FilledTonalButton(onClick = { onOpenAgent(key) }) { Text(stringResource(R.string.history_open_agent)) }
                }
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (request.truncated) Text(stringResource(R.string.request_truncated_notice), style = MaterialTheme.typography.bodySmall)
        val message = row.message.ifBlank { exchange?.message.orEmpty() }
        CompositionLocalProvider(LocalPageSearch provides search) {
            val ask = request.ask
            if (message.isNotBlank() || ask?.isNote == true) TonalSectionCard(contentPadding = 14.dp) {
                if (ask?.isNote == true) {
                    Text(stringResource(if (ask.awayReport) R.string.inbox_kind_away_report else R.string.note_title),
                        style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                }
                if (message.isBlank()) return@TonalSectionCard
                if (ask?.isMarkdown == false) {
                    SelectableHistoryText(AnnotatedString(message))
                } else {
                    val mac = owner ?: MacRuntimeState(entry.macId, entry.macName)
                    val browser = remember(backend, request) {
                        val editor = RequestEditor(controller, RequestKey(entry.macId, request.id), context.applicationContext, Draft())
                        AttachmentBrowser(editor, request, scope,
                            onOpenTodo = { controller.postDeepLink(DeepLinkTarget.Todo(it, entry.macId)) },
                            editable = { false })
                    }
                    RequestMarkdown(message, browser, mac, inlineRefs, request.refs, readOnly = true)
                    AttachmentDialogs(browser, mac)
                }
            }
            if (responses.isNotEmpty()) TonalSectionCard(contentPadding = 14.dp) {
                SelectableHistoryText(responses)
            }
        }
        val local = request.ask?.message?.files.orEmpty().filter { it.isImage }
        val messagePictures = exchange?.pictures?.ifEmpty { null } ?: local
        // Answer images are upload IDs. Only a Mac history exchange supplies downloadable asset references.
        val replyPictures = entry.answers.flatMap { exchange?.qs?.getOrNull(it.q)?.pictures.orEmpty() }
        val pictures = messagePictures + inlineRefs.mapNotNull { it.asset } + replyPictures
        pictures.filter { it.isImage }.distinctBy { it.assetId }.forEach {
            Picture(backend, entry.macId, it.assetId, it.name, it.thumb, it.preview, !it.gone && !it.tooLarge)
        }
        val key = row.key
        val lastPage = pages.lastOrNull()
        val cursor = lastPage?.items?.lastOrNull()?.id
        val hasPictures = local.isNotEmpty() || entry.answers.any { it.images.isNotEmpty() }
        if (exchange == null && hasPictures && key != null && owner?.online == true &&
            owner.caps.sessionHistory && owner.caps.historyPictures &&
            (lastPage == null || (lastPage.more && cursor != null))) {
            FilledTonalButton(onClick = {
                scope.launch {
                    try {
                        error = null
                        backend.fetchSessionHistory(key.macId, key.agentKey, beforeId = cursor)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        error = e.message ?: context.getString(R.string.error_action_failed)
                    }
                }
            }) { Text(if (cursor == null) stringResource(R.string.history_load_pictures) else stringResource(R.string.request_earlier_exchanges)) }
        }
    }
    if (info) row.key?.let { key ->
        val mac = state.macs[key.macId]
        LaunchedEffect(key, mac?.online) {
            if (mac?.online == true && mac.caps.sessionHistory) {
                try {
                    backend.fetchSessionTitleHistory(key.macId, key.agentKey)
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    error = e.message
                }
            }
        }
        AlertDialog(
            onDismissRequest = { info = false }, title = { Text(stringResource(R.string.request_session_info)) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(row.heading, style = MaterialTheme.typography.titleMedium)
                    Text("${mac?.displayName ?: entry.macName} · ${request.agent.label} · ${request.project.name}")
                    request.sessionInfo?.let {
                        val speed = when (it.speed) {
                            TaskSpeed.FAST -> stringResource(R.string.history_speed_fast)
                            TaskSpeed.STANDARD -> stringResource(R.string.history_speed_standard)
                            null -> null
                        }
                        Text(listOfNotNull(it.model, it.reasoning, speed, it.workspace).joinToString(" · "))
                        it.context?.let { usage -> Text(stringResource(R.string.history_context_remaining, usage.remainingPercent)) }
                    }
                    Text(stringResource(R.string.session_info_title_history), style = MaterialTheme.typography.titleSmall)
                    if (mac?.online != true) Text(stringResource(R.string.history_offline_titles))
                    else if (!mac.caps.sessionHistory) Text(stringResource(R.string.history_update_titles))
                    if (row.changes.isEmpty()) Text(stringResource(R.string.history_no_titles))
                    row.changes.asReversed().forEachIndexed { i, change ->
                        Text(change.title)
                        val current = if (i == 0 && change.title == row.title) stringResource(R.string.history_current) else null
                        val source = when (change.src) {
                            "agent" -> stringResource(R.string.session_info_agent)
                            "manual" -> stringResource(R.string.history_manual)
                            "auto" -> stringResource(R.string.history_auto)
                            "backfill" -> stringResource(R.string.history_backfill)
                            else -> change.src
                        }
                        Text(listOfNotNull(date(change.t), source, current).joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { info = false; onEdit(key.macId, key.agentKey, row.title) }) { Text(stringResource(R.string.inbox_edit_mark)) }
            },
            dismissButton = { TextButton(onClick = { info = false }) { Text(stringResource(R.string.action_close)) } },
        )
    }
}

@Composable
private fun Picture(
    backend: RemoteBackend, macId: String, id: String, name: String, thumb: String?, preview: Boolean, available: Boolean,
) = key(id) {
    var open by remember { mutableStateOf(false) }
    val bytes = remember(thumb) { thumb?.let { runCatching { decodeBase64Url(it) }.getOrNull() } }
    TonalCard(onClick = if (available || bytes != null) ({ open = true }) else null) {
        Column {
            if (bytes != null) AsyncImage(bytes, name, Modifier.fillMaxWidth().heightIn(max = 200.dp))
            Text(if (available) stringResource(R.string.history_view, name) else stringResource(R.string.history_unavailable, name), Modifier.padding(14.dp),
                color = if (available) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    if (open) Dialog(onDismissRequest = { open = false }) {
        val context = LocalContext.current
        var original by remember { mutableStateOf(!preview) }
        var image by remember { mutableStateOf(bytes) }
        var error by remember { mutableStateOf<String?>(null) }
        var loading by remember { mutableStateOf(available) }
        LaunchedEffect(original) {
            if (!available) return@LaunchedEffect
            loading = true
            error = null
            try {
                image = backend.fetchAsset(macId, id, if (original) null else "preview")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: context.getString(R.string.history_unavailable, name)
            } finally {
                loading = false
            }
        }
        Surface(shape = MaterialTheme.shapes.large) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(name, style = MaterialTheme.typography.titleMedium)
                if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                image?.let { AsyncImage(it, name, Modifier.fillMaxWidth().weight(1f, fill = false)) }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                Row {
                    if (!original && available) TextButton(onClick = { original = true }) { Text(stringResource(R.string.attachment_original)) }
                    TextButton(onClick = { open = false }) { Text(stringResource(R.string.action_close)) }
                }
            }
        }
    }
}
