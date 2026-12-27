package com.naituw.humaninloop.android.ui.common

import android.content.Context
import android.text.format.DateUtils
import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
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
        Toast.makeText(context, error.message ?: context.getString(R.string.error_action_failed), Toast.LENGTH_LONG).show()
    }
}

@Composable
fun AwayActiveBanner(controller: AppController, state: EngineState, modifier: Modifier = Modifier) {
    val away = state.macs.values.filter { it.away?.global != null }
    if (away.isEmpty()) return
    val awayMacIds = away.filter { it.online }.map { it.macId }
    val context = LocalContext.current
    val offlineSuffix = " (${stringResource(R.string.status_offline)})"
    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
    ) {
        Row(
            Modifier.padding(start = 14.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Rounded.Bedtime, null, Modifier.size(20.dp))
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.away_banner_active), style = MaterialTheme.typography.titleSmall)
                Text(
                    away.joinToString { it.displayName + if (it.online) "" else offlineSuffix },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onTertiaryContainer.copy(alpha = 0.85f),
                )
            }
            FilledTonalButton(
                enabled = awayMacIds.isNotEmpty(),
                onClick = {
                    controller.scope.launchUi(context) { controller.backend.setAway(awayMacIds, enabled = false) }
                },
                shape = CircleShape,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            ) {
                Text(
                    text = stringResource(if (away.size > 1) R.string.action_end_all_away else R.string.action_end_away),
                    style = MaterialTheme.typography.labelMedium,
                )
            }
        }
    }
}

/**
 * Compact bottom strip shown above the navigation bar on root list tabs when Away mode is active,
 * matching iOS `AwayStrip.swift` without stealing header space on pushed detail screens.
 */
@Composable
fun AwayBottomStrip(controller: AppController, state: EngineState, modifier: Modifier = Modifier) {
    val away = state.macs.values.filter { it.away?.global != null }
    if (away.isEmpty()) return
    val awayMacIds = away.filter { it.online }.map { it.macId }
    val context = LocalContext.current
    val offlineSuffix = " (${stringResource(R.string.status_offline)})"
    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.tertiaryContainer,
        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
    ) {
        Row(
            Modifier.padding(start = 12.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.Rounded.Bedtime, null, Modifier.size(18.dp))
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.away_banner_active), style = MaterialTheme.typography.labelLarge)
                Text(
                    away.joinToString { it.displayName + if (it.online) "" else offlineSuffix },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onTertiaryContainer.copy(alpha = 0.85f),
                    maxLines = 1,
                )
            }
            TextButton(
                enabled = awayMacIds.isNotEmpty(),
                onClick = {
                    controller.scope.launchUi(context) { controller.backend.setAway(awayMacIds, enabled = false) }
                },
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
            ) {
                Text(
                    text = stringResource(if (away.size > 1) R.string.action_end_all_away else R.string.action_end_away),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }
    }
}

@Composable
fun TrafficReminderBanner(reminder: TrafficReminder?, modifier: Modifier = Modifier) {
    if (reminder == null) return
    var closed by rememberSaveable(reminder.gigabytes) { mutableStateOf(false) }
    if (closed) return
    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.secondaryContainer,
        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
    ) {
        Row(
            Modifier.padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Rounded.DataUsage, null, Modifier.size(20.dp))
            Text(
                text = stringResource(
                    if (reminder.reached) R.string.traffic_reminder_reached else R.string.traffic_reminder_approaching,
                    reminder.gigabytes,
                ),
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodyMedium,
            )
            IconButton(onClick = { closed = true }) {
                Icon(Icons.Rounded.Close, stringResource(R.string.dismiss_reminder))
            }
        }
    }
}

@Composable
fun ConnectionStatusChip(connection: ConnectionState, modifier: Modifier = Modifier) {
    val dark = isSystemInDarkTheme()
    val colors = MaterialTheme.colorScheme
    val greenFg = AskHumanColors.successForeground(dark)
    val greenBg = if (dark) Color(0xFF133322) else Color(0xFFDCFCE7)
    val (dotColor, bgColor, fgColor, label) = when (connection) {
        is ConnectionState.Connected -> StatusColors(greenFg, greenBg, greenFg, stringResource(R.string.status_connected))
        is ConnectionState.Connecting -> StatusColors(
            colors.primary,
            colors.primaryContainer.copy(alpha = 0.78f),
            colors.onPrimaryContainer,
            stringResource(R.string.status_connecting),
        )
        is ConnectionState.Error -> StatusColors(
            colors.error,
            colors.errorContainer,
            colors.onErrorContainer,
            stringResource(R.string.status_connection_error),
        )
        ConnectionState.Disconnected -> StatusColors(
            colors.onSurfaceVariant,
            colors.surfaceContainerHigh,
            colors.onSurfaceVariant,
            stringResource(R.string.status_offline),
        )
    }
    Surface(modifier, shape = CircleShape, color = bgColor, contentColor = fgColor) {
        Row(
            Modifier.padding(horizontal = 11.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(Modifier.size(7.dp).background(dotColor, CircleShape))
            Text(label, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
        }
    }
}

private data class StatusColors(val dot: Color, val bg: Color, val fg: Color, val label: String)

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
    Text(
        DateUtils.getRelativeTimeSpanString(
            timestampMs, now, DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE,
        ).toString(),
        modifier,
        color = color,
        style = style,
        maxLines = 1,
    )
}
