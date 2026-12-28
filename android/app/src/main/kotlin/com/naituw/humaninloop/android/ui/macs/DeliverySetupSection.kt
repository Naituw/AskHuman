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
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.RomFamily
import com.naituw.humaninloop.android.platform.RomGuideInfo
import com.naituw.humaninloop.android.platform.openSettings
import com.naituw.humaninloop.android.push.FcmPushTransport
import com.naituw.humaninloop.android.push.NotificationChannels
import com.naituw.humaninloop.android.push.ProbeResult
import com.naituw.humaninloop.android.push.PushHealth
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.ui.common.GroupedListCard
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalChoiceMenu
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.UserPreferences
import com.naituw.humaninloop.transport.MqttTransportVia
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private val DeliveryMode.persistent get() = this == DeliveryMode.BG_MQTT || this == DeliveryMode.HYBRID
private val DeliveryMode.fcm get() = this == DeliveryMode.FCM || this == DeliveryMode.HYBRID
private val DeliveryMode.unified get() = this == DeliveryMode.UNIFIED_PUSH

private data class DeliveryHealth(val permission: Boolean, val urgent: Boolean, val quiet: Boolean, val exempt: Boolean) {
    val ready get() = permission && urgent && quiet && exempt
}

private fun readHealth(context: Context, controller: AppController) = DeliveryHealth(
    Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED,
    NotificationChannels.canPost(context, NotificationChannels.URGENT),
    NotificationChannels.canPost(context, NotificationChannels.QUIET),
    controller.capabilities.isIgnoringBatteryOptimizations(context),
)

@Composable
private fun connectionLabel(state: ConnectionState) = when (state) {
    ConnectionState.Disconnected -> stringResource(R.string.status_offline)
    ConnectionState.Connecting -> stringResource(R.string.status_connecting)
    is ConnectionState.Connected -> {
        val via = if (state.via == MqttTransportVia.DIRECT) stringResource(R.string.status_via_direct) else state.via.name
        "${stringResource(R.string.status_connected)} · $via"
    }
    is ConnectionState.Error -> "${stringResource(R.string.status_connection_error)} · ${state.reason}"
}

// The receivers persist results outside EngineState. Observe changes and read through the transport APIs.
@Composable
internal fun transportRevision(name: String): Int {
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
internal fun DeliverySummaryRow(
    controller: AppController, state: EngineState, mode: DeliveryMode, persistent: Boolean,
    unified: UnifiedPushTransport, onOpen: () -> Unit,
) {
    val context = LocalContext.current
    var health by remember { mutableStateOf(readHealth(context, controller)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { health = readHealth(context, controller) }
    val revision = transportRevision("unified-push")
    val distributor by produceState<PushHealth?>(null, mode, revision) {
        value = if (mode.unified) withContext(Dispatchers.IO) { unified.health() } else null
    }
    val devices = state.macs.values
    val mqttReady = persistent && devices.all { it.bgMqttSupported } && state.connection is ConnectionState.Connected
    val fcmReady = devices.isNotEmpty() && devices.all { it.fcmVerified }
    val unifiedReady = devices.isNotEmpty() &&
        distributor?.available == true && distributor?.registered == true &&
        devices.all { it.unifiedPushVerified }
    val transportReady = when (mode) {
        DeliveryMode.UNIFIED_PUSH -> unifiedReady
        DeliveryMode.FOREGROUND_ONLY -> false
        else -> (!mode.persistent || mqttReady) && (!mode.fcm || fcmReady)
    }
    val healthy = health.ready && transportReady && devices.isNotEmpty()
    val transport = when {
        mode == DeliveryMode.UNIFIED_PUSH && unifiedReady -> R.string.delivery_transport_unifiedpush_verified
        mode == DeliveryMode.UNIFIED_PUSH -> R.string.delivery_transport_unifiedpush_unverified
        mode.fcm && !fcmReady -> R.string.delivery_transport_fcm_unverified
        mode == DeliveryMode.HYBRID -> R.string.delivery_hybrid
        mode == DeliveryMode.FCM -> R.string.delivery_transport_fcm_verified
        mode == DeliveryMode.BG_MQTT && devices.isNotEmpty() && devices.all { it.isDirect } ->
            R.string.delivery_transport_bg_direct
        mode == DeliveryMode.BG_MQTT -> R.string.delivery_transport_bg_mqtt
        else -> R.string.delivery_transport_foreground
    }
    GroupedListCard {
        Row(
            Modifier.fillMaxWidth().clickable(onClick = onOpen).padding(horizontal = 14.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                if (healthy) Icons.Rounded.CheckCircle else Icons.Rounded.Warning, null,
                tint = if (healthy) AskHumanColors.successForeground(isSystemInDarkTheme())
                    else AskHumanColors.attentionForeground(isSystemInDarkTheme()),
            )
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(stringResource(R.string.delivery_title), style = MaterialTheme.typography.titleMedium)
                Text(
                    stringResource(
                        if (healthy) R.string.macs_delivery_subtitle_healthy else R.string.macs_delivery_subtitle_attention,
                        stringResource(transport),
                    ),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
internal fun DeliverySetupSection(
    controller: AppController,
    state: EngineState,
    prefs: UserPreferences,
    unified: UnifiedPushTransport,
    guide: RomGuideInfo?,
    blocked: Boolean,
    initialProbeMacId: String?,
    onConsumedProbeMacId: () -> Unit,
) {
    val context = LocalContext.current
    val capabilities = controller.capabilities
    val direct = capabilities.supportsPersistentMqtt
    val scope = rememberCoroutineScope()
    var linkedProbe by rememberSaveable { mutableStateOf<String?>(null) }
    val probeTarget = initialProbeMacId ?: linkedProbe
    var health by remember { mutableStateOf(readHealth(context, controller)) }
    var error by remember { mutableStateOf<String?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        health = readHealth(context, controller)
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { health = readHealth(context, controller) }
    val mode = prefs.deliveryMode
    val persistent = direct && mode.persistent
    val systemReady = health.ready
    val mqttAvailable = direct && !blocked && guide?.supported != false
    var unifiedHealth by remember { mutableStateOf<PushHealth?>(null) }
    var distributors by remember { mutableStateOf<List<String>>(emptyList()) }
    val unifiedRevision = transportRevision("unified-push")
    var refresh by remember { mutableIntStateOf(0) }
    LaunchedEffect(mode, unifiedRevision, refresh) {
        if (mode.unified) reportErrors(context, { error = it }) {
            distributors = withContext(Dispatchers.IO) { unified.distributors() }
            unifiedHealth = withContext(Dispatchers.IO) { unified.health() }
        }
    }
    fun choose(next: DeliveryMode) {
        error = null
        scope.launch {
            reportErrors(context, { error = it }) {
                linkedProbe = null
                if (mode != next) controller.updatePreferences { it.copy(deliveryMode = next) }
            }
        }
    }

    TonalSectionCard(stringResource(R.string.delivery_title)) {
        Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (direct) ModeOption(stringResource(R.string.delivery_bg_mqtt), stringResource(R.string.delivery_bg_mqtt_desc),
                mode == DeliveryMode.BG_MQTT) { choose(DeliveryMode.BG_MQTT) }
            ModeOption(stringResource(R.string.delivery_fcm), stringResource(R.string.delivery_fcm_desc),
                mode == DeliveryMode.FCM) { choose(DeliveryMode.FCM) }
            if (direct) ModeOption(stringResource(R.string.delivery_hybrid), stringResource(R.string.delivery_hybrid_desc),
                mode == DeliveryMode.HYBRID) { choose(DeliveryMode.HYBRID) }
            ModeOption(stringResource(R.string.delivery_unifiedpush), stringResource(R.string.delivery_unifiedpush_desc),
                mode == DeliveryMode.UNIFIED_PUSH) { choose(DeliveryMode.UNIFIED_PUSH) }
            ModeOption(stringResource(R.string.delivery_foreground_only), stringResource(R.string.delivery_foreground_only_desc),
                mode == DeliveryMode.FOREGROUND_ONLY) { choose(DeliveryMode.FOREGROUND_ONLY) }
        }
        if (persistent) {
            SoftDivider()
            fun interval(seconds: Int) = context.getString(R.string.delivery_seconds, seconds)
            TonalChoiceMenu(stringResource(R.string.delivery_keepalive), interval(prefs.bgKeepAliveSecs),
                listOf(60, 120, 240), ::interval) { seconds ->
                controller.updatePreferences { it.copy(bgKeepAliveSecs = seconds) }
            }
            Text(stringResource(R.string.delivery_keepalive_hint), style = MaterialTheme.typography.bodySmall)
            PreferenceSwitch(stringResource(R.string.delivery_boot_restore), prefs.bootRestoreEnabled) { enabled ->
                controller.updatePreferences { it.copy(bootRestoreEnabled = enabled) }
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
    TonalSectionCard(stringResource(R.string.delivery_health_title)) {
        val colors = MaterialTheme.colorScheme
        val green = AskHumanColors.successForeground(isSystemInDarkTheme())
        Text(stringResource(R.string.delivery_transport_title), style = MaterialTheme.typography.titleSmall)
        if (mode.unified) {
            HealthRow(stringResource(R.string.delivery_unified_distributor), stringResource(when {
                unified.distributorPackage == null -> R.string.delivery_not_registered
                unified.endpointRejected -> R.string.delivery_unified_unavailable
                unifiedHealth?.available == false -> R.string.delivery_unified_unavailable
                unified.endpoint != null -> R.string.delivery_unified_registered
                else -> R.string.delivery_unified_waiting
            }))
        }
        if (state.macs.isEmpty()) {
            Text(stringResource(R.string.macs_empty_body))
        } else {
            state.macs.values.forEach { mac ->
                HealthRow(mac.displayName, mac.transport(mode, mqttAvailable))
            }
        }
        HealthRow(stringResource(R.string.delivery_health_connection), connectionLabel(state.connection))
        if (persistent && blocked) {
            Text(stringResource(R.string.delivery_health_fgs_blocked), color = colors.error)
        }
        if (persistent || state.connection !is ConnectionState.Connected) {
            FilledTonalButton(onClick = {
                if (persistent) capabilities.reconnectPersistentMqtt(context)
                else scope.launch { reportErrors(context, { error = it }) { controller.backend.reconnect() } }
            }) { Text(stringResource(R.string.action_reconnect)) }
        }
        SoftDivider()
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = if (!systemReady) colors.errorContainer else green.copy(alpha = 0.12f),
            contentColor = if (!systemReady) colors.onErrorContainer else colors.onSurface,
        ) {
            Row(
                Modifier.fillMaxWidth().padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    if (!systemReady) Icons.Rounded.Warning else Icons.Rounded.CheckCircle,
                    contentDescription = null,
                    tint = if (!systemReady) colors.onErrorContainer else green,
                )
                Text(if (!systemReady) stringResource(R.string.delivery_health_degraded) else stringResource(R.string.delivery_health_passed), style = MaterialTheme.typography.titleSmall)
            }
        }
        HealthRow(stringResource(R.string.delivery_health_notif_perm), when {
            Build.VERSION.SDK_INT < 33 -> stringResource(R.string.delivery_health_not_required)
            health.permission -> stringResource(R.string.delivery_health_granted)
            else -> stringResource(R.string.delivery_health_denied)
        })
        HealthRow(stringResource(R.string.delivery_health_urgent), if (health.urgent) stringResource(R.string.delivery_health_on) else stringResource(R.string.delivery_health_off))
        HealthRow(stringResource(R.string.delivery_health_quiet), if (health.quiet) stringResource(R.string.delivery_health_on) else stringResource(R.string.delivery_health_off))
        if (!health.permission || !health.urgent || !health.quiet) {
            Text(stringResource(R.string.delivery_health_notif_warn), color = MaterialTheme.colorScheme.error)
            if (Build.VERSION.SDK_INT >= 33 && !health.permission) {
                Button(onClick = { permission.launch(Manifest.permission.POST_NOTIFICATIONS) }) { Text(stringResource(R.string.delivery_health_allow_notif)) }
            }
            FilledTonalButton(onClick = {
                openSettings(context, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            }) { Text(stringResource(R.string.delivery_health_notif_settings)) }
        }
        SoftDivider()
        HealthRow(stringResource(R.string.delivery_health_battery), if (health.exempt) stringResource(R.string.delivery_health_exempt) else stringResource(R.string.delivery_health_restricted))
        if (!health.exempt) {
            Text(stringResource(R.string.delivery_health_battery_warn), color = MaterialTheme.colorScheme.error)
            FilledTonalButton(onClick = {
                if (persistent) capabilities.requestBatteryOptimizationExemption(context)
                else openSettings(context, Intent(Settings.ACTION_BATTERY_SAVER_SETTINGS))
            }) { Text(if (persistent) stringResource(R.string.delivery_health_allow_battery) else stringResource(R.string.delivery_health_battery_settings)) }
        }
    }
    if (guide != null) RomWizard(guide, prefs.romWizardCompleted) { completed ->
        controller.updatePreferences { it.copy(romWizardCompleted = completed) }
    }
    if (mode.unified) {
        UnifiedPushSection(unified, distributors, unifiedRevision, { refresh++ }) {
            choose(DeliveryMode.FOREGROUND_ONLY)
        }
    }
    if (probeTarget != null || mode.fcm || mode.unified) {
        ProbeVerifier(
            controller = controller,
            state = state,
            health = health,
            unified = unified,
            unifiedMode = mode.unified,
            unifiedRevision = unifiedRevision,
            probeTarget = probeTarget,
            reveal = initialProbeMacId != null,
            onRevealed = {
                linkedProbe = probeTarget
                onConsumedProbeMacId()
            },
            clearHighlight = { linkedProbe = null },
            choose = ::choose,
        )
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RomWizard(guide: RomGuideInfo, completed: Boolean, change: (Boolean) -> Unit) {
    val context = LocalContext.current
    val name = when (guide.family) {
        RomFamily.XIAOMI -> stringResource(R.string.delivery_rom_xiaomi)
        RomFamily.HUAWEI -> stringResource(R.string.delivery_rom_huawei)
        RomFamily.HARMONY_NEXT -> stringResource(R.string.delivery_rom_harmony_next)
        RomFamily.COLOR_OS -> stringResource(R.string.delivery_rom_color)
        RomFamily.ORIGIN_OS -> stringResource(R.string.delivery_rom_origin)
        RomFamily.MAGIC_OS -> stringResource(R.string.delivery_rom_magic)
    }
    TonalSectionCard(stringResource(R.string.delivery_rom_title, name)) {
        if (guide.family == RomFamily.HARMONY_NEXT || !guide.supported) {
            Surface(color = MaterialTheme.colorScheme.errorContainer, shape = MaterialTheme.shapes.medium) {
                Text(guide.steps.joinToString("\n"), Modifier.fillMaxWidth().padding(12.dp))
            }
        } else {
            guide.steps.forEachIndexed { i, step -> Text("${i + 1}. $step") }
            Text(stringResource(R.string.delivery_rom_hint),
                style = MaterialTheme.typography.bodySmall)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = { openSettings(context, Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }) {
                    Text(stringResource(R.string.delivery_health_battery_settings))
                }
                FilledTonalButton(onClick = {
                    openSettings(context, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")))
                }) { Text(stringResource(R.string.delivery_rom_app_settings)) }
            }
            PreferenceSwitch(stringResource(R.string.delivery_rom_tested), completed, change)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UnifiedPushSection(
    transport: UnifiedPushTransport,
    distributors: List<String>,
    revision: Int,
    onRefresh: () -> Unit,
    unregister: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    val current = remember(revision) { transport.distributorPackage }
    val endpointRejected = remember(revision) { transport.endpointRejected }
    val hasEndpoint = remember(revision) { transport.endpoint != null }
    var selected by remember(distributors, current) { mutableStateOf(current ?: distributors.firstOrNull()) }
    TonalSectionCard(stringResource(R.string.delivery_unifiedpush)) {
        Text(stringResource(R.string.delivery_unified_hint), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (distributors.isEmpty()) {
            Text(stringResource(R.string.delivery_unified_missing))
        } else {
            TonalChoiceMenu(stringResource(R.string.delivery_unified_distributor), selected.orEmpty(), distributors, { it }) { selected = it }
            Button(enabled = selected in distributors, onClick = {
                val target = selected ?: return@Button
                scope.launch {
                    error = null
                    reportErrors(context, { error = it }) {
                        transport.register(target)
                        onRefresh()
                    }
                }
            }) { Text(stringResource(R.string.delivery_unified_register)) }
        }
        if (current != null) {
            HealthRow(
                current,
                stringResource(
                    when {
                        endpointRejected -> R.string.delivery_unified_unavailable
                        hasEndpoint -> R.string.delivery_unified_registered
                        else -> R.string.delivery_unified_waiting
                    },
                ),
            )
        }
        if (endpointRejected) {
            Text(stringResource(R.string.delivery_unified_rejected), color = MaterialTheme.colorScheme.error)
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = onRefresh) { Text(stringResource(R.string.delivery_unified_refresh)) }
            if (current != null) {
                TextButton(onClick = unregister) { Text(stringResource(R.string.delivery_unified_remove)) }
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun ProbeVerifier(
    controller: AppController,
    state: EngineState,
    health: DeliveryHealth,
    unified: UnifiedPushTransport,
    unifiedMode: Boolean,
    unifiedRevision: Int,
    probeTarget: String?,
    reveal: Boolean,
    onRevealed: () -> Unit,
    clearHighlight: () -> Unit,
    choose: (DeliveryMode) -> Unit,
) {
    val context = LocalContext.current
    val direct = controller.capabilities.supportsPersistentMqtt
    val fcmTransport = remember { FcmPushTransport(context) }
    val scope = rememberCoroutineScope()
    val devices = state.macs.values.toList()
    val provider = if (unifiedMode) "unifiedpush" else "fcm"
    fun MacRuntimeState.supportsProbe(): Boolean =
        caps.pushProbe && (!unifiedMode || caps.unifiedPush)

    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    val mac = if (probeTarget != null) state.macs[probeTarget] else {
        state.macs[selected]?.takeIf { it.supportsProbe() }
            ?: devices.firstOrNull { it.online && it.supportsProbe() }
            ?: devices.firstOrNull { it.supportsProbe() }
    }
    val id = probeTarget ?: mac?.macId
    val resultAnchor = remember { BringIntoViewRequester() }
    var placed by remember { mutableStateOf(false) }
    LaunchedEffect(reveal, placed, id) {
        if (reveal && placed) {
            selected = id
            resultAnchor.bringIntoView()
            onRevealed()
        }
    }
    val push = mac?.pushState
    val phase = mac?.probeStatus
    val revision = transportRevision("push-probes")
    val result = remember(revision, id, phase, push?.regGeneration) {
        id?.let { controller.notificationPresenter.probeResult(it, push?.regGeneration) }
    }
    var busy by remember { mutableStateOf(false) }
    var failure by remember(id, unifiedMode) { mutableStateOf<String?>(null) }
    var gms by remember { mutableStateOf<Boolean?>(null) }
    var diagnostics by remember { mutableStateOf<PushHealth?>(null) }
    var registered by remember(id, unifiedMode) { mutableStateOf(false) }
    var accepted by remember(id, push?.regGeneration) { mutableStateOf(false) }

    val unifiedEndpointReady = remember(unifiedRevision) { unified.endpoint != null && !unified.endpointRejected }
    val transportAvailable = if (unifiedMode) unifiedEndpointReady else gms == true
    val hasGeneration = push?.regGeneration != null && push.provider == provider && push.status !in setOf("missing", "gone")
    val modeActive = if (unifiedMode) state.deliveryMode.unified else state.deliveryMode.fcm
    val canRegister = mac?.online == true && mac.supportsProbe() && modeActive && health.urgent && transportAvailable
    val shown = result == ProbeResult.POSTED
    // A generation can already be verified when the user starts a new test.
    val verified = push?.verified == true && hasGeneration && (phase == "verified" || phase == null)
    val received = result != null || phase == "received" || verified
    val failed = phase == "timeout" || phase == "failed" || push?.status == "gone" ||
        result == ProbeResult.BLOCKED || result == ProbeResult.REJECTED_NOT_LOCKED || failure != null ||
        (!unifiedMode && gms == false)
    val testing = phase in setOf("scheduled", "sent", "accepted", "received") && !failed
    LaunchedEffect(phase, id) {
        when (phase) {
            "scheduled" -> accepted = false
            "accepted" -> accepted = true
        }
    }
    var expiringSoon by remember { mutableStateOf(false) }
    LaunchedEffect(fcmTransport, unified, unifiedMode, push?.regGeneration, revision, unifiedRevision) {
        reportErrors(context, { failure = it }) {
            if (unifiedMode) {
                expiringSoon = withContext(Dispatchers.IO) { unified.health().expiringSoon }
            } else {
                gms = withContext(Dispatchers.IO) { fcmTransport.isAvailable() }
                expiringSoon = withContext(Dispatchers.IO) { fcmTransport.health().expiringSoon }
            }
        }
    }
    fun perform(action: suspend () -> Unit) {
        failure = null
        busy = true
        scope.launch {
            try {
                reportErrors(context, { failure = it }, action)
            } finally {
                busy = false
            }
        }
    }

    TonalSectionCard(
        stringResource(if (unifiedMode) R.string.delivery_unified_probe_title else R.string.delivery_probe_title),
    ) {
        Text(stringResource(R.string.delivery_probe_check), style = MaterialTheme.typography.titleSmall)
        Text(
            if (unifiedMode) {
                when {
                    !unifiedEndpointReady -> stringResource(R.string.delivery_unified_probe_missing_endpoint)
                    !health.urgent -> stringResource(R.string.delivery_probe_allow)
                    else -> stringResource(R.string.delivery_unified_probe_ready)
                }
            } else {
                when {
                    gms == null -> stringResource(R.string.delivery_probe_checking)
                    gms == false -> stringResource(R.string.delivery_probe_no_gms)
                    !health.urgent -> stringResource(R.string.delivery_probe_allow)
                    else -> stringResource(R.string.delivery_probe_ready)
                }
            },
        )
        if (devices.isEmpty()) Text(stringResource(R.string.delivery_probe_pair))
        devices.filterNot { it.supportsProbe() }.forEach {
            Text(
                stringResource(
                    if (unifiedMode) R.string.delivery_unified_probe_update_mac else R.string.delivery_probe_update_mac,
                    it.displayName,
                ),
                color = MaterialTheme.colorScheme.error,
            )
        }
        val capable = devices.filter { it.supportsProbe() }
        if (capable.isNotEmpty()) {
            fun name(device: MacRuntimeState) = if (device.online) device.displayName
                else "${device.displayName} · ${context.getString(R.string.status_offline)}"
            TonalChoiceMenu(stringResource(R.string.delivery_probe_mac), mac?.let(::name) ?: stringResource(R.string.todos_choose_mac),
                capable, ::name, enabled = !busy) {
                selected = it.macId
                clearHighlight()
            }
        }
        SoftDivider()
        Text(
            stringResource(if (unifiedMode) R.string.delivery_unified_probe_register else R.string.delivery_probe_register),
            style = MaterialTheme.typography.titleSmall,
        )
        Button(enabled = canRegister && !busy && !testing, onClick = {
            selected = id
            perform {
                if (unifiedMode) {
                    unified.syncToEngine(force = true, targetMacId = id)
                } else {
                    fcmTransport.register(targetMacId = id)
                    gms = true
                }
                registered = true
                expiringSoon = false
            }
        }) {
            Text(
                stringResource(
                    when {
                        registered || hasGeneration -> R.string.delivery_probe_refresh
                        unifiedMode -> R.string.delivery_unified_probe_sync
                        else -> R.string.delivery_probe_token
                    },
                ),
            )
        }
        if (expiringSoon) {
            Text(
                stringResource(if (unifiedMode) R.string.delivery_unified_probe_expiring else R.string.delivery_probe_expiring),
                color = MaterialTheme.colorScheme.error,
            )
        }
        if (registered && !hasGeneration) Text(stringResource(R.string.delivery_probe_wait))
        Text(stringResource(R.string.delivery_probe_schedule), style = MaterialTheme.typography.titleSmall)
        Button(
            enabled = canRegister && hasGeneration && !busy && !testing,
            onClick = {
                selected = id
                if (id != null) perform {
                    accepted = false
                    controller.backend.startPushProbe(id, delaySecs = 12)
                }
            },
        ) { Text(if (failed) stringResource(R.string.delivery_probe_retry) else stringResource(R.string.delivery_probe_send)) }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Text(stringResource(R.string.delivery_probe_lock), style = MaterialTheme.typography.titleSmall,
            color = if (testing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
        Text(stringResource(R.string.delivery_probe_lock_hint))
        Text(stringResource(R.string.delivery_probe_progress), style = MaterialTheme.typography.titleSmall)
        ProbeStage(stringResource(R.string.delivery_probe_registered), registered || hasGeneration, push?.status == "gone")
        ProbeStage(
            stringResource(if (unifiedMode) R.string.delivery_unified_probe_accepted else R.string.delivery_probe_accepted),
            accepted || phase == "accepted" || verified || (phase == "received" && push?.probeStatus == "accepted"),
            phase == "failed",
        )
        ProbeStage(stringResource(R.string.delivery_probe_received), received, phase == "timeout" && !received)
        ProbeStage(stringResource(R.string.delivery_probe_shown), shown || verified, result == ProbeResult.BLOCKED || result == ProbeResult.REJECTED_NOT_LOCKED)
        SoftDivider()
        val colors = MaterialTheme.colorScheme
        Surface(
            Modifier.fillMaxWidth().bringIntoViewRequester(resultAnchor).onPlaced { placed = true },
            shape = MaterialTheme.shapes.medium,
            color = if (probeTarget != null) colors.primaryContainer else colors.surfaceContainerLow,
            contentColor = if (probeTarget != null) colors.onPrimaryContainer else colors.onSurface,
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(listOfNotNull(stringResource(R.string.delivery_probe_result), mac?.displayName).joinToString(" · "),
                    style = MaterialTheme.typography.titleSmall)
                Text(when {
                    result == ProbeResult.REJECTED_NOT_LOCKED -> stringResource(R.string.delivery_probe_unlocked)
                    result == ProbeResult.BLOCKED -> stringResource(R.string.delivery_probe_blocked)
                    phase == "timeout" -> stringResource(if (unifiedMode) R.string.delivery_unified_probe_timeout else R.string.delivery_probe_timeout)
                    phase == "failed" || push?.status == "gone" -> stringResource(if (unifiedMode) R.string.delivery_unified_probe_failed else R.string.delivery_probe_failed)
                    verified -> stringResource(if (unifiedMode) R.string.delivery_unified_probe_verified else R.string.delivery_probe_verified, mac?.displayName.orEmpty())
                    shown -> stringResource(R.string.delivery_probe_posted)
                    testing -> stringResource(R.string.delivery_probe_running)
                    else -> stringResource(if (unifiedMode) R.string.delivery_unified_probe_unverified else R.string.delivery_probe_unverified)
                }, color = if (failed) MaterialTheme.colorScheme.error else LocalContentColor.current)
            }
        }
        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (failed) {
            if (direct) {
                Text(stringResource(R.string.delivery_probe_mqtt_hint))
                Button(enabled = !busy, onClick = { choose(DeliveryMode.BG_MQTT) }) { Text(stringResource(R.string.delivery_probe_use_mqtt)) }
            } else {
                Text(stringResource(if (unifiedMode) R.string.delivery_unified_probe_network_hint else R.string.delivery_probe_network_hint))
                FilledTonalButton(enabled = !busy, onClick = { choose(DeliveryMode.FOREGROUND_ONLY) }) { Text(stringResource(R.string.delivery_probe_use_foreground)) }
            }
        }
        if (!unifiedMode) {
            TextButton(enabled = !busy, onClick = {
                perform {
                    gms = withContext(Dispatchers.IO) { fcmTransport.isAvailable() }
                    diagnostics = fcmTransport.health()
                }
            }) { Text(stringResource(R.string.delivery_probe_diagnostics)) }
            diagnostics?.let { status ->
                Text(when {
                    status.relay == null -> stringResource(R.string.delivery_probe_no_relay)
                    !status.available -> stringResource(R.string.delivery_probe_unavailable)
                    !status.registered -> stringResource(R.string.delivery_probe_need_token)
                    else -> stringResource(R.string.delivery_probe_reachable)
                })
            }
        }
    }
}

@Composable
private fun ProbeStage(label: String, complete: Boolean, failed: Boolean) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(label, Modifier.weight(1f))
        Text(when {
            failed -> stringResource(R.string.status_failed)
            complete -> stringResource(R.string.delivery_probe_confirmed)
            else -> stringResource(R.string.delivery_probe_pending)
        }, color = when {
            failed -> MaterialTheme.colorScheme.error
            complete -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        }, style = MaterialTheme.typography.labelLarge)
    }
}
