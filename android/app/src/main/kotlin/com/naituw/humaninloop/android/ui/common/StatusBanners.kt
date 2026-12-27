package com.naituw.humaninloop.android.ui.common

import android.content.Context
import android.text.format.DateUtils
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.store.TrafficReminder
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal fun CoroutineScope.launchUi(context: Context, action: suspend () -> Unit) = launch {
    try {
        action()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        Toast.makeText(context, error.message ?: "Action failed", Toast.LENGTH_LONG).show()
    }
}

@Composable
fun AwayActiveBanner(controller: AppController, state: EngineState, modifier: Modifier = Modifier) {
    val away = state.macs.values.filter { it.away?.global != null }
    if (away.isEmpty()) return
    val awayMacIds = away.filter { it.online }.map { it.macId }
    val context = LocalContext.current
    Surface(modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.tertiaryContainer) {
        Column(Modifier.fillMaxWidth()) {
            Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(Icons.Rounded.Bedtime, null, Modifier.size(20.dp))
                Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
                    Text("Away mode active", style = MaterialTheme.typography.titleSmall)
                    Text(away.joinToString { it.displayName + if (it.online) "" else " (offline)" },
                        style = MaterialTheme.typography.bodySmall)
                }
                TextButton(enabled = awayMacIds.isNotEmpty(), onClick = {
                    controller.scope.launchUi(context) { controller.backend.setAway(awayMacIds, enabled = false) }
                }) { Text("End away") }
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
        }
    }
}

@Composable
fun TrafficReminderBanner(reminder: TrafficReminder?, modifier: Modifier = Modifier) {
    if (reminder == null) return
    var closed by rememberSaveable(reminder.gigabytes) { mutableStateOf(false) }
    if (closed) return
    Surface(modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.secondaryContainer) {
        Row(Modifier.padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Rounded.DataUsage, null, Modifier.size(20.dp))
            val status = if (reminder.reached) "reached" else "is approaching"
            Text("Monthly traffic $status ${reminder.gigabytes} GB", Modifier.weight(1f),
                style = MaterialTheme.typography.bodyMedium)
            IconButton(onClick = { closed = true }) { Icon(Icons.Rounded.Close, "Dismiss reminder") }
        }
    }
}

@Composable
fun ConnectionStatusChip(connection: ConnectionState, modifier: Modifier = Modifier) {
    val (icon, label) = when (connection) {
        is ConnectionState.Connected -> Icons.Rounded.CloudDone to "Connected"
        is ConnectionState.Connecting -> Icons.Rounded.Sync to "Connecting"
        is ConnectionState.Error -> Icons.Rounded.ErrorOutline to "Connection error"
        ConnectionState.Disconnected -> Icons.Rounded.CloudOff to "Offline"
    }
    val colors = MaterialTheme.colorScheme
    Surface(modifier, shape = CircleShape,
        color = if (connection is ConnectionState.Error) colors.errorContainer else colors.surfaceVariant) {
        Row(Modifier.padding(horizontal = 9.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            Icon(icon, null, Modifier.size(15.dp))
            Text(label, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
fun RelativeTimeText(
    timestampMs: Long,
    modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodySmall,
    color: Color = MaterialTheme.colorScheme.onSurfaceVariant,
) {
    val now by produceState(System.currentTimeMillis(), timestampMs) {
        while (true) {
            value = System.currentTimeMillis()
            delay(DateUtils.MINUTE_IN_MILLIS)
        }
    }
    Text(DateUtils.getRelativeTimeSpanString(timestampMs, now, DateUtils.MINUTE_IN_MILLIS,
        DateUtils.FORMAT_ABBREV_RELATIVE).toString(), modifier, color = color, style = style, maxLines = 1)
}
