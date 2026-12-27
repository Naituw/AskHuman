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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.engine.EngineState
import kotlinx.coroutines.launch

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
    var excluded by rememberSaveable { mutableStateOf(listOf<String>()) }
    var instruction by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var submitting by remember { mutableStateOf(false) }
    val selected = state.macs.values.filter { it.online && it.caps.away && it.macId !in excluded }.map { it.macId }
    val awayMacs = state.awayMacIds()

    fun submit(start: Boolean) {
        submitting = true
        error = null
        scope.launch {
            agentAction({ error = it }) {
                if (start) controller.backend.setAway(selected, true, instruction)
                else controller.backend.setAway(awayMacs, false)
                onDismiss()
            }
            submitting = false
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = MaterialTheme.colorScheme.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = CircleShape, color = MaterialTheme.colorScheme.tertiaryContainer) {
                    Icon(Icons.Rounded.DarkMode, null, Modifier.padding(10.dp), tint = MaterialTheme.colorScheme.onTertiaryContainer)
                }
                Text("Away Mode", style = MaterialTheme.typography.headlineSmall)
            }
            Text(
                "Selected Macs will ask agents to use their best judgment and continue. Escalated questions can still reach you.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            TonalSectionCard {
                if (state.macs.isEmpty()) Text("Pair a Mac to use Away Mode.")
                state.macs.values.forEachIndexed { index, mac ->
                    if (index > 0) SoftDivider()
                    val enabled = mac.online && mac.caps.away
                    val checked = mac.macId in selected
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                            value = checked, enabled = enabled && !submitting, role = Role.Checkbox,
                        ) { select -> excluded = if (select) excluded - mac.macId else excluded + mac.macId },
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
                                when {
                                    !mac.online -> "Offline"
                                    !mac.caps.away -> "Update required"
                                    mac.away?.global != null -> "Away"
                                    else -> "Online"
                                },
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
                        label = "Auto-reply instructions (optional)",
                        minLines = 3, maxLines = 6,
                    )
                    Text(
                        "${instruction.codePointCount(0, instruction.length)} / 500",
                        modifier = Modifier.align(Alignment.End).padding(end = 12.dp),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(
                onClick = { submit(true) },
                enabled = selected.isNotEmpty() && !submitting,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = CircleShape,
            ) {
                Text("Start Away")
            }
            if (awayMacs.isNotEmpty()) {
                FilledTonalButton(onClick = { submit(false) }, enabled = !submitting, modifier = Modifier.fillMaxWidth()) {
                    Text("End All Away")
                }
            }
            TextButton(onClick = onDismiss, modifier = Modifier.fillMaxWidth()) { Text("Cancel") }
        }
    }
}
