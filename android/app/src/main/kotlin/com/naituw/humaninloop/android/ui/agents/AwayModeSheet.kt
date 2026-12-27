package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DarkMode
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.engine.EngineState
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

internal fun EngineState.awayMacIds() = macs.values
    .filter { it.online && it.caps.away && it.away?.global != null }
    .map { it.macId }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AwayModeSheet(
    controller: AppController,
    state: EngineState,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val eligible = state.macs.values.filter { it.online && it.caps.away }.map { it.macId }
    var selectedMacIds by rememberSaveable { mutableStateOf<Set<String>>(eligible.toSet()) }
    var instruction by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<Int?>(null) }
    var submitting by remember { mutableStateOf(false) }
    val selected = eligible.filter { it in selectedMacIds }
    val awayMacs = state.awayMacIds()

    fun submit(start: Boolean) {
        submitting = true
        error = null
        scope.launch {
            agentAction({ error = it }) {
                val ids = if (start) selected else awayMacs
                val backend = controller.backend
                val note = instruction.trim().takeIf { start && it.isNotEmpty() }
                backend.setAway(ids, start, note)
                val confirmed = withTimeoutOrNull(8_000) {
                    backend.state.first { snapshot ->
                        ids.all { id ->
                            val away = snapshot.macs[id]?.away ?: return@all false
                            if (start) away.global != null && away.global?.note == note else away.global == null
                        }
                    }
                }
                if (confirmed != null) onDismiss() else error = R.string.error_action_failed
            }
            submitting = false
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!submitting) onDismiss() },
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { it != SheetValue.Hidden || !submitting },
        ),
    ) {
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding().verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = CircleShape, color = MaterialTheme.colorScheme.tertiaryContainer) {
                    Icon(Icons.Rounded.DarkMode, null, Modifier.padding(10.dp), tint = MaterialTheme.colorScheme.onTertiaryContainer)
                }
                Text(stringResource(R.string.away_sheet_title), style = MaterialTheme.typography.headlineSmall)
            }
            Text(
                stringResource(R.string.away_sheet_body),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            TonalSectionCard {
                if (eligible.isEmpty()) Text(stringResource(R.string.away_sheet_no_macs))
                state.macs.values.forEachIndexed { index, mac ->
                    if (index > 0) SoftDivider()
                    val enabled = mac.online && mac.caps.away
                    val checked = mac.macId in selected
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                            value = checked, enabled = enabled && !submitting, role = Role.Checkbox,
                        ) { select ->
                            selectedMacIds = if (select) selectedMacIds + mac.macId else selectedMacIds - mac.macId
                        },
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            deviceIconVector(mac.icon), null,
                            tint = if (checked) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Column(Modifier.weight(1f)) {
                            Text(mac.displayName, style = MaterialTheme.typography.titleMedium)
                            Text(
                                stringResource(when {
                                    !mac.online -> R.string.status_offline
                                    !mac.caps.away -> R.string.status_connection_blocked
                                    mac.away?.global != null -> R.string.agent_detail_mode_away
                                    else -> R.string.status_online
                                }),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Checkbox(checked = checked, onCheckedChange = null, enabled = enabled && !submitting)
                    }
                }
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    TonalTextField(
                        value = instruction,
                        onValueChange = { if (it.codePointCount(0, it.length) <= 500) instruction = it },
                        enabled = !submitting,
                        label = stringResource(R.string.away_sheet_instructions),
                        minLines = 3, maxLines = 6,
                    )
                    Text(
                        "${instruction.codePointCount(0, instruction.length)} / 500",
                        modifier = Modifier.align(Alignment.End).padding(end = 12.dp),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            error?.let {
                Text(stringResource(it), Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    color = MaterialTheme.colorScheme.error)
            }
            Button(
                onClick = { submit(true) },
                enabled = selected.isNotEmpty() && !submitting,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = CircleShape,
            ) {
                Text(stringResource(R.string.away_sheet_start))
            }
            if (awayMacs.isNotEmpty()) {
                FilledTonalButton(onClick = { submit(false) }, enabled = !submitting, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.agents_end_all_away))
                }
            }
            TextButton(onClick = onDismiss, enabled = !submitting, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.action_cancel))
            }
        }
    }
}
