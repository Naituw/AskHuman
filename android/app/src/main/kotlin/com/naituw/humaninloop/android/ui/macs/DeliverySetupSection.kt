package com.naituw.humaninloop.android.ui.macs

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.platform.RomFamily
import com.naituw.humaninloop.android.platform.RomGuideInfo
import com.naituw.humaninloop.android.platform.openSettings
import com.naituw.humaninloop.android.push.FcmPushTransport
import com.naituw.humaninloop.android.push.NotificationChannels
import com.naituw.humaninloop.android.push.ProbeResult
import com.naituw.humaninloop.android.push.PushHealth
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalChoiceMenu
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.UserPreferences
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private val DeliveryMode.persistent get() = this == DeliveryMode.BG_MQTT || this == DeliveryMode.HYBRID
private val DeliveryMode.fcm get() = this == DeliveryMode.FCM || this == DeliveryMode.HYBRID

private data class DeliveryHealth(val permission: Boolean, val urgent: Boolean, val quiet: Boolean, val exempt: Boolean)

private fun readHealth(context: Context, controller: AppController) = DeliveryHealth(
    Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED,
    NotificationChannels.canPost(context, NotificationChannels.URGENT),
    NotificationChannels.canPost(context, NotificationChannels.QUIET),
    controller.capabilities.isIgnoringBatteryOptimizations(context),
)

private fun connectionLabel(state: ConnectionState) = when (state) {
    ConnectionState.Disconnected -> "Disconnected"
    ConnectionState.Connecting -> "Connecting…"
    is ConnectionState.Connected -> "Connected · ${state.via}"
    is ConnectionState.Error -> "Connection error · ${state.reason}"
}

// The receivers persist results outside EngineState. Observe changes and read through the transport APIs.
@Composable
private fun transportRevision(name: String): Int {
    val context = LocalContext.current
    var version by remember { mutableIntStateOf(0) }
    DisposableEffect(context, name) {
        val prefs = context.getSharedPreferences(name, Context.MODE_PRIVATE)
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> version++ }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { version++ }
    return version
}

@Composable
internal fun DeliverySetupSection(controller: AppController, state: EngineState, prefs: UserPreferences) {
    val context = LocalContext.current
    val capabilities = controller.capabilities
    val direct = capabilities.supportsPersistentMqtt
    val scope = rememberCoroutineScope()
    val unified = remember { UnifiedPushTransport(context) }
    var unifiedSelected by rememberSaveable { mutableStateOf(unified.distributorPackage != null) }
    var health by remember { mutableStateOf(readHealth(context, controller)) }
    var error by remember { mutableStateOf<String?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        health = readHealth(context, controller)
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { health = readHealth(context, controller) }
    val mode = prefs.deliveryMode
    val persistent = direct && mode.persistent
    val guide = if (direct) capabilities.romKeepaliveSteps(context) else null
    val unsupported = guide?.family == RomFamily.HARMONY_NEXT
    val degraded = !health.permission || !health.urgent || !health.quiet || !health.exempt ||
        state.connection !is ConnectionState.Connected || (persistent && unsupported)
    fun choose(next: DeliveryMode?) {
        error = null
        scope.launch {
            reportErrors({ error = it }) {
                if (next != null && unified.distributorPackage != null) unified.disable()
                unifiedSelected = next == null
                // UnifiedPush owns its distributor. MQTT sync stays foreground-only in that mode.
                val target = next ?: DeliveryMode.FOREGROUND_ONLY
                if (mode != target) controller.updatePreferences { it.copy(deliveryMode = target) }
            }
        }
    }

    TonalSectionCard("Push and background delivery") {
        Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (direct) ModeOption("Background Direct MQTT", "Recommended for Mainland China",
                !unifiedSelected && mode == DeliveryMode.BG_MQTT) { choose(DeliveryMode.BG_MQTT) }
            ModeOption("Google FCM", "Overseas / Google Play services",
                !unifiedSelected && mode == DeliveryMode.FCM) { choose(DeliveryMode.FCM) }
            if (direct) ModeOption("Hybrid", "MQTT + FCM fallback",
                !unifiedSelected && mode == DeliveryMode.HYBRID) { choose(DeliveryMode.HYBRID) }
            ModeOption("UnifiedPush (M3)", "Use an installed distributor", unifiedSelected) { choose(null) }
            ModeOption("Foreground only", "Sync while the app is open",
                !unifiedSelected && mode == DeliveryMode.FOREGROUND_ONLY) { choose(DeliveryMode.FOREGROUND_ONLY) }
        }
        if (persistent) {
            SoftDivider()
            TonalChoiceMenu("Keepalive", "${prefs.bgKeepAliveSecs}s", listOf(60, 120, 240), { "${it}s" }) { seconds ->
                controller.updatePreferences { it.copy(bgKeepAliveSecs = seconds) }
            }
            Text("The new interval takes effect on the next connection.", style = MaterialTheme.typography.bodySmall)
            PreferenceSwitch("Restore after reboot and unlock", prefs.bootRestoreEnabled) { enabled ->
                controller.updatePreferences { it.copy(bootRestoreEnabled = enabled) }
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
    TonalSectionCard("Delivery health") {
        val colors = MaterialTheme.colorScheme
        val green = if (isSystemInDarkTheme()) AskHumanColors.SuccessGreenDark else AskHumanColors.SuccessGreen
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = if (degraded) colors.errorContainer else AskHumanColors.SuccessGreen.copy(alpha = 0.14f),
            contentColor = if (degraded) colors.onErrorContainer else colors.onSurface,
        ) {
            Row(
                Modifier.fillMaxWidth().padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    if (degraded) Icons.Rounded.Warning else Icons.Rounded.CheckCircle,
                    contentDescription = null,
                    tint = if (degraded) colors.error else green,
                )
                Text(if (degraded) "Degraded" else "System checks passed", style = MaterialTheme.typography.titleSmall)
            }
        }
        HealthRow("Connection", connectionLabel(state.connection))
        HealthRow("Notification permission", when {
            Build.VERSION.SDK_INT < 33 -> "No runtime permission required"
            health.permission -> "Granted"
            else -> "Denied"
        })
        HealthRow("Urgent", if (health.urgent) "On" else "Off")
        HealthRow("Quiet", if (health.quiet) "On" else "Off")
        if (!health.permission || !health.urgent || !health.quiet) {
            Text("Notifications are disabled for some or all alerts. You may miss reminders.", color = MaterialTheme.colorScheme.error)
            if (Build.VERSION.SDK_INT >= 33 && !health.permission) {
                Button(onClick = { permission.launch(Manifest.permission.POST_NOTIFICATIONS) }) { Text("Allow notifications") }
            }
            FilledTonalButton(onClick = {
                openSettings(context, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            }) { Text("Notification settings") }
        }
        SoftDivider()
        HealthRow("Battery optimization", if (health.exempt) "Exempt" else "Restricted")
        if (!health.exempt) {
            Text("Alerts may be delayed when the screen is locked.", color = MaterialTheme.colorScheme.error)
            FilledTonalButton(onClick = {
                if (persistent) capabilities.requestBatteryOptimizationExemption(context)
                else openSettings(context, Intent(Settings.ACTION_BATTERY_SAVER_SETTINGS))
            }) { Text(if (persistent) "Allow unrestricted battery use" else "Battery settings") }
        }
        if (persistent || state.connection !is ConnectionState.Connected) {
            FilledTonalButton(onClick = {
                if (persistent) capabilities.reconnectPersistentMqtt(context)
                else scope.launch { reportErrors({ error = it }) { controller.backend.reconnect() } }
            }) { Text("Reconnect") }
        }
    }
    if (guide != null) RomWizard(guide, prefs.romWizardCompleted) { completed ->
        controller.updatePreferences { it.copy(romWizardCompleted = completed) }
    }
    if (unifiedSelected) {
        UnifiedPushSection(unified) { choose(DeliveryMode.FOREGROUND_ONLY) }
    } else if (mode == DeliveryMode.FCM || (direct && mode == DeliveryMode.HYBRID)) {
        ProbeVerifier(controller, state, health, ::choose)
    }
}

@Composable
private fun HealthRow(label: String, value: String) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.End)
    }
}

@Composable
private fun ModeOption(title: String, detail: String, selected: Boolean, select: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(if (selected) colors.primaryContainer.copy(alpha = 0.40f) else Color.Transparent)
            .selectable(selected, role = Role.RadioButton, onClick = select)
            .padding(12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        RadioButton(selected, onClick = null)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall, color = if (selected) colors.onPrimaryContainer else colors.onSurface)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
        }
    }
}

@Composable
private fun RomWizard(guide: RomGuideInfo, completed: Boolean, change: (Boolean) -> Unit) {
    val context = LocalContext.current
    val zh = LocalConfiguration.current.locales[0].language == "zh"
    val name = when (guide.family) {
        RomFamily.XIAOMI -> "HyperOS / MIUI"
        RomFamily.HUAWEI -> "EMUI / HarmonyOS 4"
        RomFamily.HARMONY_NEXT -> "HarmonyOS NEXT"
        RomFamily.COLOR_OS -> "ColorOS"
        RomFamily.ORIGIN_OS -> "OriginOS"
        RomFamily.MAGIC_OS -> "MagicOS"
    }
    TonalSectionCard(if (zh) "$name 后台保活向导" else "$name background setup") {
        if (guide.family == RomFamily.HARMONY_NEXT || !guide.supported) {
            Surface(color = MaterialTheme.colorScheme.errorContainer, shape = MaterialTheme.shapes.medium) {
                Text(guide.steps.joinToString("\n"), Modifier.fillMaxWidth().padding(12.dp))
            }
        } else {
            guide.steps.forEachIndexed { i, step -> Text("${i + 1}. $step") }
            Text(if (zh) "厂商设置需手动核对，请以锁屏实测为准。" else "Check vendor settings manually and confirm delivery on the lock screen.",
                style = MaterialTheme.typography.bodySmall)
            FilledTonalButton(onClick = { openSettings(context, Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }) {
                Text(if (zh) "电池设置" else "Battery settings")
            }
            FilledTonalButton(onClick = {
                openSettings(context, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")))
            }) { Text(if (zh) "应用设置" else "App settings") }
            PreferenceSwitch(if (zh) "我已完成锁屏测试" else "I completed a lock-screen test", completed, change)
        }
    }
}

@Composable
private fun UnifiedPushSection(transport: UnifiedPushTransport, unregister: () -> Unit) {
    val scope = rememberCoroutineScope()
    val revision = transportRevision("unified-push")
    var refresh by remember { mutableIntStateOf(0) }
    var distributors by remember { mutableStateOf<List<String>>(emptyList()) }
    var health by remember { mutableStateOf<PushHealth?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var selected by remember { mutableStateOf(transport.distributorPackage) }
    LaunchedEffect(revision, refresh) {
        reportErrors({ error = it }) {
            distributors = withContext(Dispatchers.IO) { transport.distributors() }
            health = withContext(Dispatchers.IO) { transport.health() }
            if (selected == null) selected = distributors.firstOrNull()
        }
    }
    TonalSectionCard("UnifiedPush (M3)") {
        Text("The distributor provides a private endpoint. Configure your own sender to deliver to it. The public relay does not forward to this address.")
        if (distributors.isEmpty()) Text("No distributor found. Install a UnifiedPush distributor and refresh.")
        else {
            TonalChoiceMenu("Distributor", selected.orEmpty(), distributors, { it }) { selected = it }
            Button(enabled = selected in distributors, onClick = {
                val target = selected ?: return@Button
                scope.launch {
                    error = null
                    reportErrors({ error = it }) {
                        transport.register(target)
                        refresh++
                    }
                }
            }) { Text("Register distributor") }
        }
        val current = transport.distributorPackage
        if (current != null) {
            Text(current)
            Text(when {
                health?.available == false -> "Distributor unavailable"
                health?.registered == true -> "Endpoint registered"
                else -> "Waiting for an endpoint…"
            })
            TextButton(onClick = unregister) { Text("Unregister") }
        }
        TextButton(onClick = { refresh++ }) { Text("Refresh distributors") }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
}

@Composable
private fun ProbeVerifier(
    controller: AppController, state: EngineState, health: DeliveryHealth, choose: (DeliveryMode?) -> Unit,
) {
    val context = LocalContext.current
    val direct = controller.capabilities.supportsPersistentMqtt
    val transport = remember { FcmPushTransport(context) }
    val scope = rememberCoroutineScope()
    val devices = state.macs.values.toList()
    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    val mac = state.macs[selected]?.takeIf { it.caps.pushProbe } ?: devices.firstOrNull { it.online && it.caps.pushProbe }
        ?: devices.firstOrNull { it.caps.pushProbe }
    val id = mac?.macId
    val push = mac?.pushState
    val phase = mac?.probeStatus
    val revision = transportRevision("push-probes")
    val result = remember(revision, id, phase) {
        if (id != null && phase != null) controller.notificationPresenter.probeResult(id) else null
    }
    var busy by remember { mutableStateOf(false) }
    var failure by remember(id) { mutableStateOf<String?>(null) }
    var gms by remember { mutableStateOf<Boolean?>(null) }
    var diagnostics by remember { mutableStateOf<PushHealth?>(null) }
    var registered by remember { mutableStateOf(false) }
    var accepted by remember(id, push?.regGeneration) { mutableStateOf(false) }
    val hasGeneration = push?.regGeneration != null && push.provider == "fcm" && push.status !in setOf("missing", "gone")
    val canRegister = mac?.online == true && mac.caps.pushProbe && state.deliveryMode.fcm && health.urgent
    val shown = result == ProbeResult.POSTED
    // A generation can already be verified when the user starts a new test.
    val verified = phase == "verified" && push?.verified == true && hasGeneration && shown
    val received = result != null || phase == "received"
    val failed = phase == "timeout" || phase == "failed" || push?.status == "gone" ||
        result == ProbeResult.BLOCKED || result == ProbeResult.REJECTED_NOT_LOCKED || failure != null || gms == false
    val testing = phase in setOf("scheduled", "sent", "accepted", "received") && !failed
    LaunchedEffect(phase, id) {
        when (phase) {
            "scheduled" -> accepted = false
            "accepted" -> accepted = true
        }
    }
    LaunchedEffect(transport) {
        reportErrors({ failure = it }) {
            gms = withContext(Dispatchers.IO) { transport.isAvailable() }
        }
    }
    fun perform(action: suspend () -> Unit) {
        failure = null
        busy = true
        scope.launch {
            try {
                reportErrors({ failure = it }, action)
            } finally {
                busy = false
            }
        }
    }

    TonalSectionCard("Verify FCM delivery") {
        Text("1. Check this phone and select a Mac", style = MaterialTheme.typography.titleSmall)
        Text(when {
            gms == null -> "Checking Google Play services…"
            gms == false -> "Google Play services or Firebase configuration unavailable."
            !health.urgent -> "Allow notifications and enable the urgent channel first."
            else -> "Google Play services and urgent notifications available."
        })
        if (devices.isEmpty()) Text("Pair a Mac to run a test.")
        devices.filterNot { it.caps.pushProbe }.forEach {
            Text("${it.displayName} · Mac needs update to verify FCM.", color = MaterialTheme.colorScheme.error)
        }
        val capable = devices.filter { it.caps.pushProbe }
        if (capable.isNotEmpty()) {
            fun name(device: MacRuntimeState) = device.displayName + if (device.online) "" else " · Offline"
            TonalChoiceMenu("Test Mac", mac?.let(::name) ?: "Select", capable, ::name) { selected = it.macId }
        }
        SoftDivider()
        Text("2. Register with the relay", style = MaterialTheme.typography.titleSmall)
        Button(enabled = canRegister && !busy && !testing, onClick = {
            selected = id
            perform {
                transport.register()
                gms = true
                registered = true
            }
        }) { Text(if (registered || hasGeneration) "Refresh registration" else "Register FCM token") }
        if (registered && !hasGeneration) Text("Waiting for the Mac to confirm registration…")
        Text("3. Schedule a test", style = MaterialTheme.typography.titleSmall)
        Button(
            enabled = canRegister && hasGeneration && !busy && !testing && gms == true,
            onClick = {
                selected = id
                if (id != null) perform {
                    accepted = false
                    controller.backend.startFcmProbe(id, delaySecs = 12)
                }
            },
        ) { Text(if (failed) "Retry lock-screen test" else "Send test in 12 seconds") }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Text("4. Leave the app and lock the screen immediately.", style = MaterialTheme.typography.titleSmall,
            color = if (testing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
        Text("Keep the phone locked until the alert arrives. Tap it or reopen AskHuman to confirm receipt with the Mac.")
        Text("5. Delivery progress", style = MaterialTheme.typography.titleSmall)
        ProbeStage("Registered", registered || hasGeneration, push?.status == "gone")
        ProbeStage("Relay Accepted", accepted || phase == "accepted" || verified ||
            (phase == "received" && push?.probeStatus == "accepted"), phase == "failed")
        ProbeStage("Device Received", received, phase == "timeout" && !received)
        ProbeStage("Notification Shown", shown, result == ProbeResult.BLOCKED || result == ProbeResult.REJECTED_NOT_LOCKED)
        SoftDivider()
        Text("6. Verification result", style = MaterialTheme.typography.titleSmall)
        Text(when {
            result == ProbeResult.REJECTED_NOT_LOCKED -> "Received while unlocked or in the foreground. Lock the phone and retry."
            result == ProbeResult.BLOCKED -> "Received, but Android blocked the notification. Check notification settings."
            phase == "timeout" -> "FCM unverified after 60 seconds. This network may block Google push."
            phase == "failed" || push?.status == "gone" -> "FCM unverified. Registration or relay delivery failed."
            verified -> "FCM verified by ${mac?.displayName}."
            shown -> "Notification posted. Waiting for Mac confirmation."
            testing -> "Test running · Up to 60 seconds"
            else -> "FCM unverified. Registration alone does not confirm delivery."
        }, color = if (failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface)
        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (failed) {
            if (direct) {
                Text("For reliable delivery on this network, switch to persistent MQTT.")
                Button(onClick = { choose(DeliveryMode.BG_MQTT) }) { Text("Use background MQTT") }
            } else {
                Text("Check Google Play services, mobile data and VPN routing. Retry on another network or use foreground sync.")
                FilledTonalButton(onClick = { choose(DeliveryMode.FOREGROUND_ONLY) }) { Text("Use foreground only") }
            }
        }
        TextButton(enabled = !busy, onClick = {
            perform {
                gms = withContext(Dispatchers.IO) { transport.isAvailable() }
                diagnostics = transport.health()
            }
        }) { Text("Run network diagnostics") }
        diagnostics?.let { status ->
            Text(when {
                status.relay == null -> "Relay unreachable or unconfigured."
                !status.available -> "FCM unavailable on this device or relay."
                !status.registered -> "Relay reachable. Register this phone."
                else -> "Relay reachable and token registered."
            })
        }
    }
}

@Composable
private fun ProbeStage(label: String, complete: Boolean, failed: Boolean) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Text(when {
            failed -> "Failed"
            complete -> "Confirmed"
            else -> "Pending"
        }, color = when {
            failed -> MaterialTheme.colorScheme.error
            complete -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        }, style = MaterialTheme.typography.labelLarge)
    }
}
