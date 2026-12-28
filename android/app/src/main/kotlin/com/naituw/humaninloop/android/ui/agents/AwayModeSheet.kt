package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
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
import com.naituw.humaninloop.engine.ComputerMode
import com.naituw.humaninloop.engine.EngineState
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

internal fun EngineState.activeModes() = macs.values.filter { it.mode != ComputerMode.NORMAL }

internal fun ComputerMode.label() = when (this) {
    ComputerMode.NORMAL -> R.string.agent_detail_mode_normal
    ComputerMode.AWAY -> R.string.agent_detail_mode_away
    ComputerMode.PAUSED -> R.string.mode_paused
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AwayModeSheet(
    controller: AppController,
    state: EngineState,
    computerId: String? = null,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val targets = state.macs.values.filter { computerId == null || it.macId == computerId }
    val single = targets.singleOrNull()
    val active = targets.filter { it.mode != ComputerMode.NORMAL }
    val canPause = targets.any { it.away?.muteAll != null }
    var mode by rememberSaveable { mutableStateOf(
        if (computerId != null) single?.mode ?: ComputerMode.NORMAL
        else if (active.isEmpty()) ComputerMode.AWAY else ComputerMode.NORMAL
    ) }
    val eligible = targets.filter { it.canSet(mode) && it.mode != mode }
    var selectedMacIds by rememberSaveable(mode) { mutableStateOf(
        eligible.filter { single != null || mode == ComputerMode.AWAY && it.mode == ComputerMode.NORMAL }
            .map { it.macId }.toSet()
    ) }
    var instruction by rememberSaveable { mutableStateOf("") }
    val note = instruction.trim()
    val count = note.codePointCount(0, note.length)
    val tooLong = mode == ComputerMode.AWAY && count > 500
    var error by remember { mutableStateOf<Int?>(null) }
    var submitting by remember { mutableStateOf(false) }
    var confirming by remember { mutableStateOf(false) }
    val selected = eligible.filter { it.macId in selectedMacIds }

    fun submit() {
        val ids = selected.map { it.macId }
        submitting = true
        error = null
        scope.launch {
            agentAction({ error = it }) {
                val backend = controller.backend
                val sentNote = note.takeIf { mode == ComputerMode.AWAY && it.isNotEmpty() }
                backend.setMode(ids, mode, sentNote)
                val confirmed = withTimeoutOrNull(8_000) {
                    backend.state.first { snapshot ->
                        ids.all { id ->
                            val mac = snapshot.macs[id] ?: return@all false
                            mac.mode == mode && (mode != ComputerMode.AWAY || mac.away?.global?.note == sentNote)
                        }
                    }
                }
                if (confirmed != null) onDismiss() else error = R.string.error_action_failed
            }
            submitting = false
        }
    }

    val action = when (mode) {
        ComputerMode.AWAY -> R.string.away_sheet_start
        ComputerMode.PAUSED -> R.string.mode_pause
        ComputerMode.NORMAL -> if (selected.isNotEmpty() && selected.all { it.mode == ComputerMode.AWAY }) R.string.action_end_away else R.string.mode_resume
    }
    if (confirming) AlertDialog(
        onDismissRequest = { confirming = false },
        title = { Text(stringResource(R.string.mode_change)) },
        text = { Text(selected.joinToString { it.displayName }) },
        confirmButton = {
            TextButton(onClick = { confirming = false; submit() }, enabled = selected.isNotEmpty()) { Text(stringResource(action)) }
        },
        dismissButton = { TextButton(onClick = { confirming = false }) { Text(stringResource(R.string.action_cancel)) } },
    )

    ModalBottomSheet(
        onDismissRequest = { if (!submitting) onDismiss() },
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { it != SheetValue.Hidden || !submitting },
        ),
    ) {
        val focusManager = LocalFocusManager.current
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding().verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(single?.displayName ?: stringResource(R.string.mode_title), style = MaterialTheme.typography.headlineSmall)
            }
            val modes = ComputerMode.entries.filter {
                when (it) {
                    ComputerMode.NORMAL -> computerId != null || active.isNotEmpty() || mode == ComputerMode.NORMAL
                    ComputerMode.PAUSED -> canPause
                    ComputerMode.AWAY -> true
                }
            }
            if (modes.size > 1) SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                modes.forEachIndexed { index, item ->
                    SegmentedButton(
                        selected = mode == item,
                        enabled = !submitting,
                        onClick = { mode = item; error = null },
                        shape = SegmentedButtonDefaults.itemShape(index, modes.size),
                        icon = {},
                    ) {
                        Text(stringResource(if (item == ComputerMode.PAUSED) R.string.mode_pause else item.label()))
                    }
                }
            }
            Text(
                stringResource(when (mode) {
                    ComputerMode.NORMAL -> R.string.mode_normal_body
                    ComputerMode.AWAY -> R.string.away_sheet_body
                    ComputerMode.PAUSED -> R.string.mode_pause_body
                }),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            val unavailable = targets.none { it.canSet(mode) }
            if (targets.size > 1 || mode == ComputerMode.AWAY || unavailable) TonalSectionCard {
                if (unavailable) Text(stringResource(R.string.away_sheet_no_macs))
                if (targets.size > 1) targets.forEachIndexed { index, mac ->
                    if (index > 0) SoftDivider()
                    val enabled = mac in eligible
                    val checked = mac in selected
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
                                    mode == ComputerMode.PAUSED && mac.away?.muteAll == null -> R.string.mode_update
                                    mac.mode != ComputerMode.NORMAL -> mac.mode.label()
                                    else -> R.string.status_online
                                }),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Checkbox(checked = checked, onCheckedChange = null, enabled = enabled && !submitting)
                    }
                }
                if (mode == ComputerMode.AWAY) Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    TonalTextField(
                        value = instruction,
                        onValueChange = { instruction = it },
                        enabled = !submitting,
                        isError = tooLong,
                        label = stringResource(R.string.away_sheet_instructions),
                        minLines = 3, maxLines = 6,
                    )
                    Text(
                        "$count / 500",
                        modifier = Modifier.align(Alignment.End).padding(end = 12.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (tooLong) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (mode == ComputerMode.PAUSED) Text(
                stringResource(R.string.mode_exceptions), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            error?.let {
                Text(stringResource(it), Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    color = MaterialTheme.colorScheme.error)
            }
            Button(
                onClick = {
                    focusManager.clearFocus()
                    if (mode != ComputerMode.NORMAL && selected.any { it.mode != ComputerMode.NORMAL }) confirming = true
                    else submit()
                },
                enabled = selected.isNotEmpty() && !tooLong && !submitting,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = CircleShape,
            ) {
                Text(stringResource(action))
            }
            TextButton(onClick = onDismiss, enabled = !submitting, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.action_cancel))
            }
        }
    }
}
