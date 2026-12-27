@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import android.content.ClipData
import android.content.ClipboardManager
import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.RequestView
import java.text.DateFormat
import java.util.Date

@Composable
internal fun SessionInfoSheet(
    editor: RequestEditor, state: EngineState, mac: MacRuntimeState, request: RequestView,
    onOpenAgent: (AgentKey) -> Unit, onEdit: (String, String, String?) -> Unit, dismiss: () -> Unit,
) {
    val key = request.agentKey
    val live = state.agents[mac.macId]?.get(key)
    val meta = request.sessionInfo
    val context = LocalContext.current
    val title = live?.title ?: request.sessionTitle
    val mark = mac.marks[key]
    val timeline = state.titleTimelines.find { it.macId == mac.macId && it.agentKey == key }?.changes.orEmpty()
    val scope = rememberCoroutineScope()
    LaunchedEffect(key, mac.online, mac.caps.sessionHistory) {
        if (key != null && mac.caps.sessionHistory && mac.online) {
            scope.launchUi(context) { editor.backend.fetchSessionTitleHistory(mac.macId, key) }
        }
    }
    fun edit() {
        if (key != null) { dismiss(); onEdit(mac.macId, key, title) }
    }
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surface) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(Modifier.padding(horizontal = 4.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                SessionAvatarWithMark(request.agent.kind, mark, Modifier.clickable(enabled = key != null) { edit() },
                    size = 52.dp, showLabel = false, cutoutColor = MaterialTheme.colorScheme.surface)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(title ?: request.agent.label, style = MaterialTheme.typography.titleLarge)
                    SessionMarkLabel(mark)
                }
            }
            TonalSectionCard {
                InfoLine("Mac", mac.displayName)
                InfoLine("Agent", request.agent.label)
                InfoLine("Project", request.project.name)
                meta?.workspace?.let { InfoLine("Workspace", it, true) }
                meta?.model?.let { InfoLine("Model", it) }
                meta?.reasoning?.let { InfoLine("Reasoning", it) }
                meta?.speed?.let { InfoLine("Speed", it.name.lowercase()) }
                meta?.maxMode?.let { InfoLine("Max mode", if (it) "On" else "Off") }
                meta?.context?.let {
                    InfoLine("Context", "${it.usedTokens} / ${it.windowTokens} · ${it.remainingPercent}% left" +
                        if (it.estimated) " (estimate)" else "")
                }
                InfoLine("Source", request.source)
                InfoLine("Created", DateUtils.formatDateTime(context, request.createdAt,
                    DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME))
                InfoLine("Request ID", request.id, true)
                if (key != null) {
                    InfoLine("Agent key", key, true)
                    InfoLine("Session ID", live?.sessionId ?: key.substringAfter(':'), true)
                }
            }
            if (key != null) {
                if (timeline.size > 1) {
                    TonalSectionCard(title = "Title history") {
                        timeline.sortedByDescending { it.t }.forEachIndexed { i, item ->
                            Column {
                                Text(item.title, style = MaterialTheme.typography.bodyLarge)
                                val date = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(item.t))
                                Text((if (i == 0) "Current · " else "") + "$date · ${item.src}",
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                if (live != null) Button(onClick = { dismiss(); onOpenAgent(AgentKey(mac.macId, key)) },
                    modifier = Modifier.fillMaxWidth()) { Text("View Agent") }
                FilledTonalButton(onClick = ::edit, modifier = Modifier.fillMaxWidth()) { Text("Edit mark & title…") }
            }
        }
    }
}

@Composable
private fun InfoLine(label: String, value: String, copy: Boolean = false) {
    val context = LocalContext.current
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.width(105.dp), style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        if (copy) IconButton({
            context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText(label, value))
        }, Modifier.size(36.dp)) {
            Icon(Icons.Rounded.ContentCopy, "Copy $label", Modifier.size(18.dp))
        }
    }
}
