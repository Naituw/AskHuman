package com.naituw.humaninloop.android.ui.marks

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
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

private val markIcons = mapOf(
    "bolt" to R.drawable.ic_mark_bolt,
    "book" to R.drawable.ic_mark_book,
    "bookmark" to R.drawable.ic_mark_bookmark,
    "bug" to R.drawable.ic_mark_bug,
    "chart" to R.drawable.ic_mark_chart,
    "chat" to R.drawable.ic_mark_chat,
    "circle" to R.drawable.ic_mark_circle,
    "code" to R.drawable.ic_mark_code,
    "diamond" to R.drawable.ic_mark_diamond,
    "fire" to R.drawable.ic_mark_fire,
    "flag" to R.drawable.ic_mark_flag,
    "flask" to R.drawable.ic_mark_flask,
    "gear" to R.drawable.ic_mark_gear,
    "globe" to R.drawable.ic_mark_globe,
    "heart" to R.drawable.ic_mark_heart,
    "moon" to R.drawable.ic_mark_moon,
    "phone" to R.drawable.ic_mark_phone,
    "rocket" to R.drawable.ic_mark_rocket,
    "shield" to R.drawable.ic_mark_shield,
    "square" to R.drawable.ic_mark_square,
    "star" to R.drawable.ic_mark_star,
    "terminal" to R.drawable.ic_mark_terminal,
    "triangle" to R.drawable.ic_mark_triangle,
    "wrench" to R.drawable.ic_mark_wrench,
)

private fun MarkEntry.view() = MarkView(glyph, color, label)
private fun markColor(id: String) = Color(0xFF000000.toInt() or SessionMarkVocab.colorHex.getValue(id))

@Composable
private fun MarkSymbol(mark: MarkView) {
    val icon = markIcons[mark.glyph.removePrefix("i:")]
    val color = markColor(mark.color)
    if (icon != null) {
        Icon(painterResource(icon), mark.glyph.removePrefix("i:"), Modifier.size(22.dp), tint = color)
    } else {
        Text(mark.glyph, color = color, style = MaterialTheme.typography.titleLarge)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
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
        mac?.online != true -> "The Mac that owns this session is offline. Reconnect to edit."
        !mac.caps.sessionMarks -> "Update AskHuman on ${mac.displayName} to edit marks and titles."
        mac.syncDeferred -> "Waiting for ${mac.displayName} to finish syncing."
        else -> null
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        key(macId, agentKey) {
            Column(Modifier.fillMaxWidth().imePadding().padding(horizontal = 20.dp, vertical = 8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Mark and title", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    TextButton(onClick = onDismiss) { Text("Done") }
                }
                val marks = mac?.marks.orEmpty()
                val common = remember(marks) {
                    marks.values.sortedByDescending { it.updatedAtMs }.groupingBy { it.view() }
                        .eachCount().entries.sortedByDescending { it.value }.take(12).map { it.key }
                }
                Editor(controller, macId, agentKey, initialTitle.orEmpty(), marks[agentKey]?.view(), common, disabled)
            }
        }
    }
}

@Composable
private fun ColumnScope.Editor(
    controller: AppController,
    macId: String,
    agentKey: String,
    initialTitle: String,
    initialMark: MarkView?,
    common: List<MarkView>,
    disabled: String?,
) {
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
    val dirty = title != savedTitle || glyph != savedMark?.glyph.orEmpty() ||
        label != savedMark?.label.orEmpty() || color != (savedMark?.color ?: "blue")
    val pending = remember { mutableStateListOf<SessionEditOp>() }
    val errors = remember { mutableStateMapOf<SessionEditOp, String>() }
    var layers by remember { mutableStateOf<List<SessionTitleLayer>?>(null) }
    var markSaved by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val backend = controller.backend
    val busy = pending.isNotEmpty()
    val scroll = rememberScrollState()

    LaunchedEffect(backend, macId, agentKey) {
        backend.events.collect { event ->
            if (event !is EngineEvent.SessionEdited || event.macId != macId) return@collect
            val result = event.result
            if (result.agentKey != agentKey || !pending.remove(result.op)) return@collect
            if (!result.ok) {
                errors[result.op] = result.error ?: "The Mac refused this change."
            } else when (result.op) {
                SessionEditOp.SET_MARK -> {
                    savedMark = result.mark
                    setMark(savedMark)
                    markSaved = true
                }
                SessionEditOp.SET_TITLE -> {
                    savedTitle = result.title?.title ?: title.trim()
                    title = savedTitle
                    layers = result.title?.layers.orEmpty()
                    scope.launch { scroll.animateScrollTo(0) }
                }
            }
        }
    }

    fun submit(op: SessionEditOp, action: suspend () -> Unit) {
        pending.add(op)
        errors.remove(op)
        scope.launch {
            try {
                action()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                pending.remove(op)
                errors[op] = e.message ?: "Could not send this change."
            }
        }
    }

    if (disabled != null) {
        Text(disabled, Modifier.padding(bottom = 24.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    Column(
        Modifier.weight(1f, fill = false).verticalScroll(scroll),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        OutlinedTextField(
            title, { title = it }, Modifier.fillMaxWidth(), enabled = !busy, singleLine = true,
            label = { Text("Session title") }, isError = invalidTitle,
            supportingText = {
                Text(if (invalidTitle) "Enter 1–$SESSION_TITLE_MAX_CHARS characters."
                    else "Renaming pins this title. The agent will skip automatic renaming.")
            },
        )
        layers?.let { results ->
            Text("Pinned · $savedTitle", style = MaterialTheme.typography.titleSmall)
            results.forEach { layer ->
                val titleLayer = when (layer.id) {
                    "askhuman" -> "AskHuman"
                    "terminal" -> "Terminal"
                    "native" -> "Native app"
                    else -> layer.id
                }
                Text(listOf(titleLayer, layer.state, layer.detail).filter(String::isNotBlank).joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (common.isNotEmpty()) {
            Text("Common marks", style = MaterialTheme.typography.titleSmall)
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                common.forEach { mark ->
                    FilterChip(
                        selected = normalized == mark, onClick = { setMark(mark) }, enabled = !busy,
                        label = {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                MarkSymbol(mark)
                                if (mark.label.isNotEmpty()) Text(mark.label)
                            }
                        },
                    )
                }
            }
        }
        OutlinedTextField(
            if (icon) "" else glyph, { glyph = it }, Modifier.fillMaxWidth(), enabled = !busy,
            singleLine = true, label = { Text("One character or choose an icon") },
            isError = glyphInvalid, supportingText = {
                if (glyphInvalid) Text("Use one visible character, without emoji or combining marks.")
            },
        )
        Column {
            SessionMarkVocab.icons.chunked(6).forEach { row ->
                Row(Modifier.fillMaxWidth()) {
                    row.forEach { id ->
                        val selected = glyph == "i:$id"
                        Box(
                            Modifier.weight(1f).height(48.dp).clip(MaterialTheme.shapes.small)
                                .background(if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                                .selectable(selected, enabled = !busy, role = Role.RadioButton, onClick = { glyph = "i:$id" }),
                            contentAlignment = Alignment.Center,
                        ) { MarkSymbol(MarkView("i:$id", color)) }
                    }
                }
            }
        }
        Text("Color · $color", style = MaterialTheme.typography.titleSmall)
        SessionMarkVocab.colors.chunked(5).forEach { row ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceAround) {
                row.forEach { id ->
                    Box(
                        Modifier.size(48.dp).clip(CircleShape).semantics { contentDescription = id }
                            .selectable(color == id, enabled = !busy, role = Role.RadioButton, onClick = { color = id })
                            .padding(4.dp).then(if (color == id) Modifier.border(2.dp, MaterialTheme.colorScheme.onSurface, CircleShape) else Modifier)
                            .padding(5.dp).background(markColor(id), CircleShape),
                    )
                }
            }
        }
        OutlinedTextField(
            label, { label = it }, Modifier.fillMaxWidth(), enabled = !busy, singleLine = true,
            label = { Text("Short label (optional)") }, isError = labelInvalid,
            supportingText = { Text("Up to ${SessionMarkVocab.maxLabelChars} characters, without emoji.") },
        )
        TextButton(onClick = { setMark(null) }, enabled = !busy && (glyph.isNotEmpty() || label.isNotEmpty())) {
            Text("Clear mark")
        }
    }
    errors.values.forEach { Text(it, color = MaterialTheme.colorScheme.error) }
    if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) {
            if (normalized != null) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    MarkSymbol(normalized)
                    Text(normalized.label, maxLines = 1)
                }
            } else if (markChanged && !glyphInvalid) Text("Remove mark")
            else if (markSaved) Text("Mark cleared")
        }
        TextButton(enabled = !busy && (dirty || errors.isNotEmpty()), onClick = {
            title = savedTitle
            setMark(savedMark)
            errors.clear()
        }) { Text("Revert") }
        Button(
            enabled = !busy && !invalidTitle && !glyphInvalid && !labelInvalid && (titleChanged || markChanged),
            onClick = {
                if (titleChanged) {
                    layers = null
                    submit(SessionEditOp.SET_TITLE) { backend.editSessionTitle(macId, agentKey, name) }
                }
                if (markChanged) {
                    markSaved = false
                    submit(SessionEditOp.SET_MARK) { backend.editSessionMark(macId, agentKey, normalized) }
                }
            },
        ) { Text("Save") }
    }
}
