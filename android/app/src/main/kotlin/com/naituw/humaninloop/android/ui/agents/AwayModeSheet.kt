package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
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
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.DarkMode, null, tint = MaterialTheme.colorScheme.tertiary)
                Text("Away Mode", style = MaterialTheme.typography.titleLarge)
            }
            Text("Selected Macs will ask agents to use their best judgment and continue. Escalated questions can still reach you.")
            if (state.macs.isEmpty()) Text("Pair a Mac to use Away Mode.")
            state.macs.values.forEach { mac ->
                val enabled = mac.online && mac.caps.away
                val checked = mac.macId in selected
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                        value = checked, enabled = enabled && !submitting, role = Role.Checkbox,
                    ) { select -> excluded = if (select) excluded - mac.macId else excluded + mac.macId },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Checkbox(checked = checked, onCheckedChange = null, enabled = enabled && !submitting)
                    Text(mac.displayName, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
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
            }
            OutlinedTextField(
                value = instruction,
                onValueChange = { if (it.codePointCount(0, it.length) <= 500) instruction = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !submitting,
                label = { Text("Auto-reply instructions (optional)") },
                supportingText = { Text("${instruction.codePointCount(0, instruction.length)} / 500") },
                minLines = 3, maxLines = 6,
            )
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(onClick = { submit(true) }, enabled = selected.isNotEmpty() && !submitting, modifier = Modifier.fillMaxWidth()) {
                Text("Start Away")
            }
            if (awayMacs.isNotEmpty()) {
                OutlinedButton(onClick = { submit(false) }, enabled = !submitting, modifier = Modifier.fillMaxWidth()) {
                    Text("End All Away")
                }
            }
            TextButton(onClick = onDismiss, modifier = Modifier.fillMaxWidth()) { Text("Cancel") }
        }
    }
}
