@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package com.naituw.humaninloop.android.ui.request

import android.content.ClipData
import android.content.ClipboardManager
import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.protocol.TaskSpeed
import kotlinx.coroutines.delay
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
    ModalBottomSheet(
        onDismissRequest = dismiss,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding()
            .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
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
                Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    InfoLine(stringResource(R.string.session_info_mac), mac.displayName)
                    InfoLine(stringResource(R.string.session_info_agent), request.agent.label)
                    InfoLine(stringResource(R.string.session_info_project), request.project.name)
                    meta?.workspace?.let { InfoLine(stringResource(R.string.session_info_workspace), it, true) }
                    meta?.model?.let { InfoLine(stringResource(R.string.session_info_model), it) }
                    meta?.reasoning?.let { InfoLine(stringResource(R.string.session_info_reasoning), it) }
                    meta?.speed?.let {
                        InfoLine(stringResource(R.string.session_info_speed),
                            stringResource(if (it == TaskSpeed.FAST) R.string.history_speed_fast else R.string.history_speed_standard))
                    }
                    meta?.maxMode?.let {
                        InfoLine(stringResource(R.string.session_info_max_mode),
                            stringResource(if (it) R.string.delivery_health_on else R.string.delivery_health_off))
                    }
                    meta?.context?.let {
                        val remaining = stringResource(R.string.history_context_remaining, it.remainingPercent)
                        val estimate = if (it.estimated) "≈ " else ""
                        InfoLine(stringResource(R.string.session_info_context), "$estimate${it.usedTokens} / ${it.windowTokens} · $remaining")
                    }
                    InfoLine(stringResource(R.string.session_info_source), request.source)
                    InfoLine(stringResource(R.string.session_info_created), DateUtils.formatDateTime(context, request.createdAt,
                        DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME))
                    InfoLine(stringResource(R.string.session_info_request_id), request.id, true)
                    if (key != null) {
                        InfoLine(stringResource(R.string.session_info_agent_key), key, true)
                        InfoLine(stringResource(R.string.session_info_session_id), live?.sessionId ?: key.substringAfter(':'), true)
                    }
                }
            }
            if (key != null) {
                if (timeline.size > 1) {
                    TonalSectionCard(title = stringResource(R.string.session_info_title_history)) {
                        timeline.sortedByDescending { it.t }.forEachIndexed { i, item ->
                            if (i > 0) SoftDivider()
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(item.title, style = MaterialTheme.typography.bodyLarge)
                                val date = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(item.t))
                                val source = when (item.src) {
                                    "agent" -> stringResource(R.string.session_info_agent)
                                    "manual", "user" -> stringResource(R.string.history_manual)
                                    "auto" -> stringResource(R.string.new_task_permission_auto)
                                    "backfill" -> stringResource(R.string.history_backfill)
                                    else -> item.src
                                }
                                val current = if (i == 0 && item.title == title) stringResource(R.string.history_current) else null
                                Text(listOfNotNull(current, date, source).joinToString(" · "),
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                if (live != null) Button(onClick = { dismiss(); onOpenAgent(AgentKey(mac.macId, key)) },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(stringResource(R.string.session_info_view_agent)) }
                FilledTonalButton(onClick = ::edit, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(stringResource(R.string.inbox_edit_mark)) }
            }
        }
    }
}

@Composable
private fun InfoLine(label: String, value: String, copy: Boolean = false) {
    val context = LocalContext.current
    Row(Modifier.fillMaxWidth().heightIn(min = 36.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.width(105.dp), style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        var copied by remember(label, value) { mutableStateOf(false) }
        val success = AskHumanColors.successForeground(isSystemInDarkTheme())
        Column(Modifier.weight(1f)) {
            Text(value, style = MaterialTheme.typography.bodyMedium)
            if (copied) Text(stringResource(R.string.action_copied), style = MaterialTheme.typography.labelMedium, color = success)
        }
        if (copy) {
            LaunchedEffect(copied) {
                if (copied) {
                    delay(1500)
                    copied = false
                }
            }
            IconButton({
                context.getSystemService(ClipboardManager::class.java)?.let {
                    it.setPrimaryClip(ClipData.newPlainText(label, value))
                    copied = true
                }
            }, Modifier.size(36.dp)) {
                val copyField = "${stringResource(R.string.action_copy)} $label"
                if (copied) Icon(Icons.Rounded.Check, copyField, Modifier.size(18.dp), tint = success)
                else Icon(Icons.Rounded.ContentCopy, copyField, Modifier.size(18.dp))
            }
        }
    }
}
