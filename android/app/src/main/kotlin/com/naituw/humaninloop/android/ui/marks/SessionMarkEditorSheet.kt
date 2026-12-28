package com.naituw.humaninloop.android.ui.marks

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.android.ui.common.SessionMarkLabel
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.markColor
import com.naituw.humaninloop.android.ui.common.markIconResource
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.SessionMarkValidator
import com.naituw.humaninloop.engine.SessionMarkVocab
import com.naituw.humaninloop.protocol.MarkEntry
import com.naituw.humaninloop.protocol.MarkView
import com.naituw.humaninloop.protocol.SESSION_TITLE_MAX_CHARS
import com.naituw.humaninloop.protocol.SessionEditOp
import com.naituw.humaninloop.protocol.SessionTitleLayer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

private fun MarkEntry.view() = MarkView(glyph, color, label)

@Composable
internal fun markName(id: String): String {
    val resource = when (id) {
        "circle" -> R.string.mark_circle
        "square" -> R.string.mark_square
        "triangle" -> R.string.mark_triangle
        "diamond" -> R.string.mark_diamond
        "star" -> R.string.mark_star
        "heart" -> R.string.mark_heart
        "bolt" -> R.string.mark_bolt
        "flag" -> R.string.mark_flag
        "bookmark" -> R.string.mark_bookmark
        "bug" -> R.string.mark_bug
        "wrench" -> R.string.mark_wrench
        "code" -> R.string.mark_code
        "terminal" -> R.string.mark_terminal
        "rocket" -> R.string.mark_rocket
        "flask" -> R.string.mark_flask
        "book" -> R.string.mark_book
        "chat" -> R.string.mark_chat
        "shield" -> R.string.mark_shield
        "gear" -> R.string.mark_gear
        "globe" -> R.string.mark_globe
        "phone" -> R.string.mark_phone
        "chart" -> R.string.mark_chart
        "fire" -> R.string.mark_fire
        "moon" -> R.string.mark_moon
        "red" -> R.string.mark_red
        "orange" -> R.string.mark_orange
        "gold" -> R.string.mark_gold
        "green" -> R.string.mark_green
        "teal" -> R.string.mark_teal
        "blue" -> R.string.mark_blue
        "indigo" -> R.string.mark_indigo
        "violet" -> R.string.mark_violet
        "pink" -> R.string.mark_pink
        "slate" -> R.string.mark_slate
        else -> return id
    }
    return stringResource(resource)
}

@Composable
private fun MarkSymbol(mark: MarkView, color: Color = markColor(mark.color)) {
    val icon = markIconResource(mark.glyph)
    if (icon != null) {
        Icon(painterResource(icon), markName(mark.glyph.removePrefix("i:")), Modifier.size(22.dp), tint = color)
    } else {
        Text(mark.glyph, color = color, style = MaterialTheme.typography.titleLarge)
    }
}

@Composable
private fun FieldHint(text: String, isError: Boolean) {
    Text(text, Modifier.padding(horizontal = 12.dp), style = MaterialTheme.typography.bodySmall,
        color = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
fun SessionMarkEditorSheet(
    controller: AppController,
    state: EngineState,
    macId: String,
    agentKey: String,
    initialTitle: String?,
    onDismiss: () -> Unit,
) {
    val mac = state.macs[macId]
    val disabled = when {
        mac?.online != true -> stringResource(R.string.mark_offline)
        !mac.caps.sessionMarks -> stringResource(R.string.mark_update, mac.displayName)
        mac.syncDeferred -> stringResource(R.string.mark_syncing, mac.displayName)
        else -> null
    }
    key(macId, agentKey) {
        val marks = mac?.marks.orEmpty()
        val common = remember(marks) {
            marks.values.sortedByDescending { it.updatedAtMs }.groupingBy { it.view() }
                .eachCount().entries.sortedByDescending { it.value }.take(12).map { it.key }
        }
        val agentKind = state.agents[macId]?.get(agentKey)?.kind
            ?: state.inbox.firstOrNull { it.macId == macId && it.view?.agentKey == agentKey }?.summary?.agent?.kind
            ?: state.history.firstOrNull { it.macId == macId && it.request.agentKey == agentKey }?.request?.agent?.kind
            ?: stringResource(R.string.app_name)
        Editor(controller, state, macId, agentKey, agentKind, initialTitle.orEmpty(), marks[agentKey]?.view(), common, disabled, onDismiss)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Editor(
    controller: AppController,
    state: EngineState,
    macId: String,
    agentKey: String,
    agentKind: String,
    initialTitle: String,
    initialMark: MarkView?,
    common: List<MarkView>,
    disabled: String?,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    var savedTitle by remember { mutableStateOf(initialTitle) }
    var savedMark by remember { mutableStateOf(initialMark) }
    var title by remember { mutableStateOf(savedTitle) }
    var glyph by remember { mutableStateOf(savedMark?.glyph.orEmpty()) }
    var color by remember { mutableStateOf(savedMark?.color ?: "blue") }
    var label by remember { mutableStateOf(savedMark?.label.orEmpty()) }
    fun setMark(mark: MarkView?) {
        glyph = mark?.glyph.orEmpty()
        color = mark?.color ?: "blue"
        label = mark?.label.orEmpty()
    }
    val icon = glyph.startsWith("i:") && glyph.drop(2) in SessionMarkVocab.icons
    val normalizedGlyph = SessionMarkValidator.normalizeGlyph(glyph)
    val normalizedLabel = SessionMarkValidator.normalizeLabel(label)
    val glyphInvalid = (glyph.isNotEmpty() || label.isNotBlank()) && normalizedGlyph == null
    val labelInvalid = normalizedLabel == null
    val normalized = if (normalizedGlyph != null && normalizedLabel != null) {
        MarkView(normalizedGlyph, color, normalizedLabel)
    } else null
    val name = title.trim()
    val titleChanged = name != savedTitle.trim()
    val invalidTitle = titleChanged && name.codePointCount(0, name.length) !in 1..SESSION_TITLE_MAX_CHARS
    val markChanged = normalized != savedMark
    val queuedEdits = remember(state.outbox, macId, agentKey) {
        state.outbox.mapNotNull { item ->
            if (item.macId != macId || item.type != com.naituw.humaninloop.protocol.WireType.SESSION_EDIT) null
            else (item.message() as? com.naituw.humaninloop.protocol.SessionEdit)?.takeIf { it.agentKey == agentKey }
        }
    }
    val queuedOps = queuedEdits.map { it.op }.toSet()
    val queuedTitle = queuedEdits.lastOrNull { it.op == SessionEditOp.SET_TITLE }
    val queuedMark = queuedEdits.lastOrNull { it.op == SessionEditOp.SET_MARK }
    val unsavedTitle = titleChanged && (queuedTitle == null || queuedTitle.title != name)
    val unsavedMark = markChanged && (queuedMark == null || queuedMark.mark != normalized)
    val dirty by rememberUpdatedState(unsavedTitle || unsavedMark || glyphInvalid || labelInvalid)
    var confirmDiscard by remember { mutableStateOf(false) }
    val submittedIds = remember { mutableStateMapOf<SessionEditOp, String>() }
    val submittedTitles = remember { mutableStateMapOf<String, String>() }
    val submittedMarks = remember { mutableStateMapOf<String, MarkView?>() }
    val activeSpinners = remember { mutableStateListOf<SessionEditOp>() }
    val errors = remember { mutableStateMapOf<SessionEditOp, String>() }
    var layers by remember { mutableStateOf<List<SessionTitleLayer>?>(null) }
    var markSaved by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val backend = controller.backend
    val canSubmitOnline = disabled == null
    val busy by rememberUpdatedState(activeSpinners.isNotEmpty() && canSubmitOnline)
    val currentMark by rememberUpdatedState(normalized)
    val scroll = rememberScrollState()

    LaunchedEffect(canSubmitOnline) {
        if (!canSubmitOnline && activeSpinners.isNotEmpty()) {
            // Stop blocking dismissal when offline while preserving submittedIds for strict ack correlation.
            activeSpinners.clear()
        }
    }

    LaunchedEffect(backend, macId, agentKey) {
        backend.events.collect { event ->
            if (event !is EngineEvent.SessionEdited || event.macId != macId) return@collect
            val result = event.result
            if (result.agentKey != agentKey) return@collect
            if (submittedIds[result.op] != result.clientMsgId) return@collect
            submittedIds.remove(result.op)
            activeSpinners.remove(result.op)
            if (!result.ok) {
                submittedTitles.remove(result.clientMsgId)
                submittedMarks.remove(result.clientMsgId)
                errors[result.op] = result.error ?: context.getString(R.string.mark_refused)
            } else when (result.op) {
                SessionEditOp.SET_MARK -> {
                    val sentMark = submittedMarks.remove(result.clientMsgId)
                    val stillMatchesDraft = currentMark == sentMark
                    savedMark = result.mark
                    if (stillMatchesDraft) setMark(savedMark)
                    markSaved = true
                }
                SessionEditOp.SET_TITLE -> {
                    val sentTitle = submittedTitles.remove(result.clientMsgId)
                    val stillMatchesDraft = title.trim() == sentTitle
                    savedTitle = result.title?.title ?: sentTitle ?: title.trim()
                    if (stillMatchesDraft) title = savedTitle
                    layers = result.title?.layers.orEmpty()
                    scope.launch { scroll.animateScrollTo(0) }
                }
            }
        }
    }

    fun submit(op: SessionEditOp, action: suspend () -> String) {
        errors.remove(op)
        val capturedTitle = name
        val capturedMark = normalized
        if (canSubmitOnline && op !in activeSpinners) activeSpinners.add(op)
        scope.launch {
            try {
                val id = action()
                submittedIds[op] = id
                if (op == SessionEditOp.SET_TITLE) submittedTitles[id] = capturedTitle
                if (op == SessionEditOp.SET_MARK) submittedMarks[id] = capturedMark
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                activeSpinners.remove(op)
                errors[op] = e.message ?: context.getString(R.string.error_action_failed)
            }
        }
    }

    fun requestDismiss() {
        if (busy) return
        if (dirty) confirmDiscard = true else onDismiss()
    }
    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { next ->
            when {
                next != SheetValue.Hidden -> true
                busy -> false
                dirty -> {
                    confirmDiscard = true
                    false
                }
                else -> true
            }
        },
    )
    ModalBottomSheet(
        onDismissRequest = ::requestDismiss,
        modifier = Modifier.statusBarsPadding(),
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        val focusManager = LocalFocusManager.current
        val keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done)
        val keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus() })
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.mark_editor_title), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                TextButton(onClick = ::requestDismiss, enabled = !busy) {
                    Text(stringResource(if (dirty) R.string.action_cancel else R.string.action_done))
                }
            }
            if (disabled != null) {
                Text(disabled, Modifier.padding(bottom = 24.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                Column(
                    Modifier.weight(1f, fill = false).verticalScroll(scroll),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        TonalTextField(
                            title, { title = it }, enabled = !busy, singleLine = true,
                            label = stringResource(R.string.mark_session_title), isError = invalidTitle,
                            trailingIcon = if (title.isNotEmpty() && !busy) ({
                                IconButton(onClick = { title = "" }) {
                                    Icon(Icons.Rounded.Close, stringResource(R.string.filter_clear))
                                }
                            }) else null,
                            keyboardOptions = keyboardOptions, keyboardActions = keyboardActions,
                        )
                        FieldHint(if (invalidTitle) stringResource(R.string.mark_title_length, SESSION_TITLE_MAX_CHARS)
                            else stringResource(R.string.mark_title_pin_hint), invalidTitle)
                    }
                    layers?.let { results ->
                        Text(stringResource(R.string.mark_pinned, savedTitle), style = MaterialTheme.typography.titleSmall)
                        results.forEach { layer ->
                            val titleLayer = when (layer.id) {
                                "askhuman" -> stringResource(R.string.app_name)
                                "terminal" -> stringResource(R.string.mark_terminal)
                                "native" -> stringResource(R.string.mark_native)
                                else -> layer.id
                            }
                            val status = stringResource(when (layer.state) {
                                "done" -> R.string.mark_updated
                                "queued" -> R.string.mark_queued
                                "failed" -> R.string.status_failed
                                else -> R.string.mark_not_synced
                            })
                            Text(listOf(titleLayer, status, layer.detail).filter(String::isNotBlank).joinToString(" · "),
                                style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                    if (common.isNotEmpty()) {
                        Text(stringResource(R.string.mark_common), style = MaterialTheme.typography.titleSmall)
                        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            common.forEach { mark ->
                                val selected = normalized == mark
                                Surface(
                                    selected = selected, onClick = { focusManager.clearFocus(); setMark(mark) }, enabled = !busy,
                                    shape = CircleShape,
                                    color = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainer,
                                ) {
                                    Row(
                                        Modifier.heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        MarkSymbol(mark)
                                        if (mark.label.isNotEmpty()) Text(mark.label, style = MaterialTheme.typography.labelLarge)
                                        if (selected) Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(16.dp))
                                    }
                                }
                            }
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        TonalTextField(
                            if (icon) "" else glyph, { glyph = it }, enabled = !busy, singleLine = true,
                            label = stringResource(R.string.mark_glyph_placeholder), isError = glyphInvalid,
                            keyboardOptions = keyboardOptions, keyboardActions = keyboardActions,
                        )
                        if (glyphInvalid) FieldHint(stringResource(R.string.mark_glyph_invalid), true)
                    }
                    BoxWithConstraints(Modifier.fillMaxWidth()) {
                        val columns = ((maxWidth + 6.dp) / (48.dp + 6.dp)).toInt().coerceIn(1, 6)
                        Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            SessionMarkVocab.icons.chunked(columns).forEach { row ->
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    row.forEach { id ->
                                        val selected = glyph == "i:$id"
                                        Box(
                                            Modifier.weight(1f).height(48.dp).clip(MaterialTheme.shapes.small)
                                                .background(if (selected) markColor(color) else MaterialTheme.colorScheme.surfaceContainer)
                                                .selectable(selected, enabled = !busy, role = Role.RadioButton) {
                                                    focusManager.clearFocus()
                                                    glyph = "i:$id"
                                                },
                                            contentAlignment = Alignment.Center,
                                        ) { MarkSymbol(MarkView("i:$id", color), if (selected) Color.White else markColor(color)) }
                                    }
                                    repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                                }
                            }
                        }
                    }
                    Text(stringResource(R.string.mark_color_label, markName(color)), style = MaterialTheme.typography.titleSmall)
                    Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        SessionMarkVocab.colors.chunked(5).forEach { row ->
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceAround) {
                                row.forEach { id ->
                                    val selected = color == id
                                    val tint = markColor(id)
                                    val name = markName(id)
                                    Box(
                                        Modifier.size(48.dp).clip(CircleShape).semantics { contentDescription = name }
                                            .background(tint.copy(alpha = if (selected) 0.22f else 0.09f))
                                            .selectable(selected, enabled = !busy, role = Role.RadioButton, onClick = { color = id })
                                            .padding(if (selected) 5.dp else 9.dp).background(tint, CircleShape),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        if (selected) Icon(Icons.Rounded.Check, contentDescription = null, tint = Color.White)
                                    }
                                }
                            }
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        TonalTextField(
                            label, { label = it }, enabled = !busy, singleLine = true,
                            label = stringResource(R.string.mark_short_label), isError = labelInvalid,
                            keyboardOptions = keyboardOptions, keyboardActions = keyboardActions,
                        )
                        FieldHint(stringResource(R.string.mark_short_label_hint), labelInvalid)
                    }
                    TextButton(onClick = { setMark(null) }, enabled = !busy && (glyph.isNotEmpty() || label.isNotEmpty())) {
                        Text(stringResource(R.string.mark_clear))
                    }
                }
            }
            if (queuedOps.isNotEmpty()) {
                Text(stringResource(R.string.mark_queued), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary)
            }
            errors.values.forEach { Text(it, color = MaterialTheme.colorScheme.error) }
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            SoftDivider(Modifier.padding(top = 6.dp))
            Row(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                val preview = normalized?.let { MarkEntry(agentKey, it.glyph, it.color, updatedAtMs = 0uL, label = it.label) }
                SessionAvatarWithMark(agentKind, preview, size = 42.dp, showLabel = false)
                Column(Modifier.weight(1f).padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(name.ifBlank { agentKind }, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall)
                    if (preview != null) SessionMarkLabel(preview)
                    else if (markChanged && !glyphInvalid) Text(stringResource(R.string.mark_remove), style = MaterialTheme.typography.bodySmall)
                    else if (markSaved) Text(stringResource(R.string.mark_cleared), style = MaterialTheme.typography.bodySmall)
                }
                if (dirty) Button(
                    shape = CircleShape,
                    enabled = disabled == null && !busy && !invalidTitle && !glyphInvalid && !labelInvalid && (unsavedTitle || unsavedMark),
                    onClick = {
                        focusManager.clearFocus()
                        if (unsavedTitle) {
                            layers = null
                            submit(SessionEditOp.SET_TITLE) { backend.editSessionTitle(macId, agentKey, name) }
                        }
                        if (unsavedMark) {
                            markSaved = false
                            submit(SessionEditOp.SET_MARK) { backend.editSessionMark(macId, agentKey, normalized) }
                        }
                    },
                ) { Text(stringResource(R.string.action_save)) }
            }
        }
    }
    if (confirmDiscard) {
        AlertDialog(
            onDismissRequest = { confirmDiscard = false },
            title = { Text(stringResource(R.string.mark_discard_title)) },
            text = { Text(stringResource(R.string.mark_discard_body)) },
            confirmButton = {
                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.action_discard), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDiscard = false }) { Text(stringResource(R.string.action_cancel)) }
            },
        )
    }
}
