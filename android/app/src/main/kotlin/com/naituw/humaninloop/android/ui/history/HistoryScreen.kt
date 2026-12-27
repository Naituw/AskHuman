package com.naituw.humaninloop.android.ui.history

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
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
import com.naituw.humaninloop.android.ui.common.RelativeTimeText
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SessionMarkLabel
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalPillChip
import com.naituw.humaninloop.android.ui.common.TonalSearchField
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.webview.PageFindController
import com.naituw.humaninloop.android.webview.WebMarkdownCallbacks
import com.naituw.humaninloop.android.webview.WebMarkdownOptions
import com.naituw.humaninloop.android.webview.WebMarkdownView
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.markdown.LinkAction
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.decodeBase64Url
import com.naituw.humaninloop.store.HistoryEntry
import com.naituw.humaninloop.store.HistoryOutcome
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.intOrNull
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
    val summary get() = listOfNotNull(entry.request.project.name, entry.macName,
        entry.outcome.name.lowercase().replace('_', ' '), entry.by).joinToString(" · ")
}

private fun historyRows(state: EngineState, query: String): List<HistoryRow> {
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
                row.summary.matches() || request.agent.label.matches() || request.confirm?.title.matches() ||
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
    onEditSessionMark: (macId: String, agentKey: String, currentTitle: String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val chinese = LocalConfiguration.current.locales[0].language == "zh"
    var query by remember(backend) { mutableStateOf("") }
    var selected by remember(backend) { mutableStateOf<String?>(null) }
    var error by remember(backend) { mutableStateOf<String?>(null) }
    val filter = if (selected == null) query.trim() else ""
    val rows = remember(state.history, state.titleTimelines, state.agents, filter) { historyRows(state, filter) }
    val row = rows.find { it.entry.id == selected }
    var confirm by remember(backend, row?.entry?.id) { mutableStateOf(false) }
    val listState = rememberLazyListState()
    BackHandler(row != null) { selected = null }
    LaunchedEffect(row == null) { if (row == null) selected = null }

    Column(modifier.fillMaxSize().padding(horizontal = 16.dp)) {
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (row == null) {
            Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("History", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
                TextButton(
                    onClick = { confirm = true },
                    enabled = state.history.isNotEmpty() || state.titleTimelines.isNotEmpty(),
                    colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                ) {
                    Text("Clear all")
                }
            }
            TonalSearchField(query, { query = it }, placeholder = "Messages, titles or former titles")
            Text("On this phone · Up to 500 entries from the last 90 days", Modifier.padding(horizontal = 4.dp, vertical = 12.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            LazyColumn(
                state = listState,
                contentPadding = PaddingValues(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (rows.isEmpty()) item { Text(if (filter.isBlank()) "No history yet." else "No matching requests.") }
                items(rows, key = { it.entry.id }) { item ->
                    TonalCard(onClick = { selected = item.entry.id }) {
                        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            HistoryIdentity(item, state)
                            item.former?.let {
                                Surface(shape = CircleShape, color = MaterialTheme.colorScheme.tertiaryContainer) {
                                    Text(if (chinese) "曾用名：$it" else "Former title: $it",
                                        Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                                        style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                            }
                            val preview = item.message.ifBlank { item.entry.request.confirm?.detail?.summary.orEmpty() }
                            if (preview.isNotBlank()) {
                                Text(preview, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                            HistoryOutcomeRow(item.entry, relative = true)
                        }
                    }
                }
            }
        } else key(row.entry.id) {
            HistoryDetail(controller, state, row, onOpenAgent, onEditSessionMark, { selected = null }, { confirm = true })
        }
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            title = { Text(if (row == null) "Clear all history?" else "Delete this entry?") },
            text = { Text(if (row == null) "All requests and saved title histories will be removed from this phone."
                else "Only this local copy will be removed. Your Mac keeps its history.") },
            confirmButton = {
                TextButton(onClick = {
                    confirm = false
                    error = null
                    scope.launch {
                        try {
                            if (row == null) backend.clearLocalHistory() else backend.deleteLocalHistory(row.entry.id)
                            selected = null
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            error = e.message ?: "Could not delete history."
                        }
                    }
                }) { Text(if (row == null) "Clear all" else "Delete", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text("Cancel") } },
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
        HistoryOutcome.ANSWERED -> if (isSystemInDarkTheme()) AskHumanColors.SuccessGreenDark else AskHumanColors.SuccessGreen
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
                entry.outcome.name.lowercase().replace('_', ' ').replaceFirstChar { it.uppercaseChar() },
                Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                style = MaterialTheme.typography.labelMedium,
            )
        }
        if (relative) RelativeTimeText(entry.finishedAtMs, Modifier.padding(vertical = 4.dp))
        else Text(date(entry.finishedAtMs), Modifier.padding(vertical = 4.dp), style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant)
    }
}

private fun AttachmentAnnotationTarget.caption(): String = when (this) {
    is AttachmentAnnotationTarget.Attachment -> name ?: path ?: "Attachment"
    is AttachmentAnnotationTarget.LinkedFile -> name ?: path
    is AttachmentAnnotationTarget.ReplyImage -> filename ?: "Reply image"
    is AttachmentAnnotationTarget.InlineHtml -> label ?: "HTML block ${blockIndex + 1}"
}

private fun HistoryEntry.responses() = buildAnnotatedString {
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
            heading("Decision")
            appendLine(it)
        }
        confirmInput?.let { appendLine(it) }
    }
    request.ask?.questions?.forEachIndexed { index, question ->
        heading(question.text)
        val selections = answers.find { it.q == index }?.sel.orEmpty()
        question.options.forEachIndexed { i, option ->
            appendLine((if (i in selections) "✓ " else "• ") + option.text)
        }
    }
    answers.forEach { answer ->
        heading(if (answers.size == 1) "Answer" else "Answer ${answer.q + 1}")
        val options = request.ask?.questions?.getOrNull(answer.q)?.options
        answer.sel.forEach { appendLine(options?.getOrNull(it)?.text ?: "Option ${it + 1}") }
        answer.text?.let { appendLine(it) }
        if (answer.images.isNotEmpty()) appendLine("${answer.images.size} images")
        if (answer.files.isNotEmpty()) appendLine("${answer.files.size} files")
    }
    if (annotations.isNotEmpty()) heading("Annotations")
    annotations.forEach { appendLine("“${it.quote}”\n${it.note}") }
    attachmentAnnotations.forEach { group ->
        heading(group.target.caption())
        when (group) {
            is AttachmentAnnotationGroup.Text -> group.entries.forEach { appendLine("“${it.quote}”\n${it.note}") }
            is AttachmentAnnotationGroup.Image -> group.marks.forEach { appendLine("#${it.number}  ${it.note.orEmpty()}") }
            is AttachmentAnnotationGroup.Html -> group.entries.forEach {
                val caption = when (it) {
                    is HtmlAnnotationEntry.Text -> it.quote
                    is HtmlAnnotationEntry.Element -> it.label
                    is HtmlAnnotationEntry.Area -> it.container ?: "Area"
                }
                appendLine("#${it.number}  $caption  ${it.note.orEmpty()}")
            }
        }
    }
    val files = request.ask?.message?.files.orEmpty()
    if (files.isNotEmpty()) heading("Attachments")
    files.forEach { appendLine(it.name) }
}

@Composable
private fun HistoryContentCard(onContentTop: (Float) -> Unit, content: @Composable () -> Unit) {
    val inset = 14.dp
    val insetPx = with(LocalDensity.current) { inset.roundToPx() }
    // Find results are relative to the content, while the scroll state uses the outer column.
    TonalSectionCard(
        modifier = Modifier.onGloballyPositioned { onContentTop(it.positionInParent().y + insetPx) },
        contentPadding = inset,
    ) { content() }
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
    val finder = remember { PageFindController() }
    val scroll = rememberScrollState()
    val density = LocalDensity.current.density
    val uri = LocalUriHandler.current
    var find by remember { mutableStateOf(false) }
    var query by remember { mutableStateOf("") }
    var sensitive by remember { mutableStateOf(false) }
    var webCount by remember { mutableIntStateOf(0) }
    var index by remember { mutableIntStateOf(-1) }
    var webTop by remember { mutableFloatStateOf(0f) }
    var nativeTop by remember { mutableFloatStateOf(0f) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    var info by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val responses = remember(entry) { entry.responses() }
    val matches = remember(responses, query, sensitive) {
        if (query.isBlank()) emptyList() else {
            val options = if (sensitive) emptySet() else setOf(RegexOption.IGNORE_CASE)
            Regex(Regex.escape(query), options).findAll(responses.text).map { it.range }.toList()
        }
    }
    val total = webCount + matches.size
    fun closeFind() {
        find = false
        query = ""
        finder.clearFind()
    }
    BackHandler(find) { closeFind() }
    LaunchedEffect(query, sensitive) {
        webCount = 0
        index = -1
        if (query.isBlank()) finder.clearFind() else finder.findInPage(query, sensitive)
    }
    fun jump(next: Int) {
        index = next
        if (next < webCount) finder.selectMatch(next)
        else {
            finder.selectMatch(-1)
            val hit = matches[next - webCount]
            val y = layout?.getBoundingBox(hit.first)?.top ?: return
            scope.launch { scroll.animateScrollTo((nativeTop + y - 28 * density).toInt().coerceAtLeast(0)) }
        }
    }

    Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
        Text("History", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
        IconButton(onClick = { if (find) closeFind() else find = true }) {
            Icon(if (find) Icons.Default.Close else Icons.Default.Search, if (find) "Close find" else "Find in page")
        }
        IconButton(onClick = delete) { Icon(Icons.Default.Delete, "Delete entry") }
    }
    if (find) {
        TonalSearchField(query, { query = it }, placeholder = "Find in page")
        Row(verticalAlignment = Alignment.CenterVertically) {
            TonalPillChip(sensitive, { sensitive = !sensitive }, "Match case", Modifier.semantics { selected = sensitive })
            Text("${index + 1} / $total", Modifier.weight(1f).padding(start = 8.dp))
            IconButton(onClick = { jump(if (index <= 0) total - 1 else index - 1) }, enabled = total > 0) {
                Icon(Icons.Default.ArrowUpward, "Previous match")
            }
            IconButton(onClick = { jump((index + 1) % total) }, enabled = total > 0) {
                Icon(Icons.Default.ArrowDownward, "Next match")
            }
        }
    }
    Column(Modifier.fillMaxWidth().verticalScroll(scroll).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        TonalSectionCard(contentPadding = 14.dp) {
            HistoryIdentity(row, state)
            HistoryOutcomeRow(entry, relative = false)
            row.key?.let { key ->
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilledTonalButton(onClick = { info = true }) { Text("Session info") }
                    FilledTonalButton(onClick = { onOpenAgent(key) }) { Text("Open agent") }
                }
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (request.truncated) Text("Only part of this request was saved.", style = MaterialTheme.typography.bodySmall)
        val message = row.message.ifBlank { exchange?.message.orEmpty() }
        if (message.isNotBlank()) HistoryContentCard({ webTop = it }) {
            WebMarkdownView(
                source = message,
                options = WebMarkdownOptions(inlineRefs = inlineRefs,
                    todoRefs = request.refs.filter { it.kind == "todo" }.associate { it.id to it.state }),
                findController = finder,
                callbacks = WebMarkdownCallbacks(
                    onFind = { result ->
                        if (query.isNotBlank()) {
                            (result["total"] as? JsonPrimitive)?.intOrNull?.let { webCount = it }
                            val top = ((result["rect"] as? JsonObject)?.get("top") as? JsonPrimitive)?.floatOrNull
                            if (top != null && index in 0 until webCount) {
                                scope.launch { scroll.animateScrollTo((webTop + (top - 28) * density).toInt().coerceAtLeast(0)) }
                            }
                        }
                    },
                    onLink = { link ->
                        when (link) {
                            is LinkAction.ExternalWeb -> runCatching { uri.openUri(link.url) }.onFailure { error = it.message }
                            is LinkAction.TodoRef -> controller.postDeepLink(DeepLinkTarget.Todo(link.id, entry.macId))
                            else -> error = "This link is unavailable in local history."
                        }
                    },
                ),
            )
        }
        if (responses.isNotEmpty()) HistoryContentCard({ nativeTop = it }) {
            val selected = matches.getOrNull(index - webCount)
            val highlighted = if (selected == null) responses else AnnotatedString.Builder(responses).apply {
                addStyle(SpanStyle(background = MaterialTheme.colorScheme.tertiaryContainer,
                    color = MaterialTheme.colorScheme.onTertiaryContainer), selected.first, selected.last + 1)
            }.toAnnotatedString()
            SelectionContainer {
                Text(highlighted, onTextLayout = { layout = it })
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
        val owner = state.macs[entry.macId]
        val hasPictures = local.isNotEmpty() || entry.answers.any { it.images.isNotEmpty() }
        if (exchange == null && hasPictures && key != null && owner?.online == true &&
            owner.caps.sessionHistory && owner.caps.historyPictures) {
            val cursor = pages.lastOrNull()?.takeIf { it.more }?.items?.lastOrNull()?.id
            FilledTonalButton(onClick = {
                scope.launch {
                    try {
                        error = null
                        backend.fetchSessionHistory(key.macId, key.agentKey, beforeId = cursor)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        error = e.message ?: "Could not load pictures."
                    }
                }
            }) { Text(if (cursor == null) "Load pictures from Mac" else "Check earlier exchanges for pictures") }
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
            onDismissRequest = { info = false }, title = { Text("Session info") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(row.heading, style = MaterialTheme.typography.titleMedium)
                    Text("${mac?.displayName ?: entry.macName} · ${request.agent.label} · ${request.project.name}")
                    request.sessionInfo?.let {
                        Text(listOfNotNull(it.model, it.reasoning, it.speed?.name, it.workspace).joinToString(" · "))
                        it.context?.let { usage -> Text("${usage.remainingPercent}% context remaining") }
                    }
                    Text("Title history", style = MaterialTheme.typography.titleSmall)
                    if (mac?.online != true) Text("Mac offline · Saved titles only")
                    else if (!mac.caps.sessionHistory) Text("Update AskHuman on the Mac to load titles.")
                    if (row.changes.isEmpty()) Text("No saved titles.")
                    row.changes.asReversed().forEachIndexed { i, change ->
                        Text(change.title)
                        val current = if (i == 0 && change.title == row.title) " · Current" else ""
                        Text("${date(change.t)} · ${change.src}$current", style = MaterialTheme.typography.bodySmall)
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { info = false; onEdit(key.macId, key.agentKey, row.title) }) { Text("Edit mark and title") }
            },
            dismissButton = { TextButton(onClick = { info = false }) { Text("Close") } },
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
            Text(if (available) "View $name" else "$name · Unavailable", Modifier.padding(14.dp),
                color = if (available) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    if (open) Dialog(onDismissRequest = { open = false }) {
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
                error = e.message ?: "Image unavailable."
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
                    if (!original && available) TextButton(onClick = { original = true }) { Text("Original") }
                    TextButton(onClick = { open = false }) { Text("Close") }
                }
            }
        }
    }
}
