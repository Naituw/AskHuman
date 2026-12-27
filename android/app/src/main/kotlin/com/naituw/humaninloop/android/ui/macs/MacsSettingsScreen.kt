package com.naituw.humaninloop.android.ui.macs

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.platform.DirectUpdateInfo
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.common.TonalChoiceMenu
import com.naituw.humaninloop.android.ui.common.TonalSectionCard
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.common.deviceIconVector
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.DeviceIcon
import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.TrafficReminderStep
import com.naituw.humaninloop.store.UserPreferences
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import java.text.NumberFormat
import java.time.YearMonth
import java.time.ZoneOffset

internal suspend fun reportErrors(context: Context, onError: (String) -> Unit, action: suspend () -> Unit) {
    try {
        action()
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        onError(e.message ?: context.getString(R.string.error_action_failed))
    }
}

@Composable
internal fun PreferenceSwitch(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(label, Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = null)
    }
}

private fun Context.iconName(icon: DeviceIcon?) = getString(when (icon) {
    null -> R.string.macs_device_icon_default
    DeviceIcon.MACBOOK -> R.string.device_icon_macbook
    DeviceIcon.MAC_MINI -> R.string.device_icon_mac_mini
    DeviceIcon.MAC_STUDIO -> R.string.device_icon_mac_studio
    DeviceIcon.IMAC -> R.string.device_icon_imac
    DeviceIcon.MAC_PRO -> R.string.device_icon_mac_pro
    DeviceIcon.PC -> R.string.device_icon_pc
    DeviceIcon.SERVER -> R.string.device_icon_server
    DeviceIcon.CLOUD -> R.string.device_icon_cloud
    DeviceIcon.IPHONE -> R.string.device_icon_iphone
    DeviceIcon.IPAD -> R.string.device_icon_ipad
    DeviceIcon.ANDROID_PHONE -> R.string.device_icon_android_phone
    DeviceIcon.ANDROID_TABLET -> R.string.device_icon_android_tablet
})

@Composable
private fun MacRuntimeState.presence() = stringResource(when {
    !online -> R.string.status_offline
    syncDeferred || !fullSynced -> R.string.status_syncing
    else -> R.string.status_online
})

@Composable
internal fun MacRuntimeState.transport(mode: DeliveryMode, persistent: Boolean, unified: Boolean): String {
    if (unified) return stringResource(R.string.delivery_transport_unifiedpush)
    val push = pushState
    val verified = push?.provider == "fcm" && push.verified == true && push.status == "ok"
    val fcm = stringResource(if (verified) R.string.delivery_transport_fcm_verified else R.string.delivery_transport_fcm_unverified)
    val mqtt = persistent && bgMqttSupported
    return when {
        mode == DeliveryMode.HYBRID && mqtt -> "${stringResource(R.string.delivery_transport_bg_mqtt)} · $fcm"
        mode == DeliveryMode.BG_MQTT && mqtt -> stringResource(R.string.delivery_transport_bg_mqtt)
        mode == DeliveryMode.FCM || mode == DeliveryMode.HYBRID -> fcm
        else -> stringResource(R.string.delivery_transport_foreground)
    }
}

@Composable
private fun MacIdentity(
    mac: MacRuntimeState, name: String, transport: String,
    modifier: Modifier = Modifier, trailing: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val green = AskHumanColors.successForeground(isSystemInDarkTheme())
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(44.dp).background(
                if (mac.online) colors.primaryContainer else colors.surfaceContainerHigh,
                RoundedCornerShape(14.dp),
            ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(deviceIconVector(mac.icon), null, tint = if (mac.online) colors.primary else colors.onSurfaceVariant)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(Modifier.size(8.dp).background(if (mac.online) green else AskHumanColors.MutedSlate, CircleShape))
                Text("${mac.presence()} · ${stringResource(R.string.macs_pending_count, mac.pendingCount)}", style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant)
            }
            Surface(shape = CircleShape, color = colors.surfaceContainer, contentColor = colors.onSurfaceVariant) {
                Text(transport, Modifier.padding(horizontal = 10.dp, vertical = 4.dp), style = MaterialTheme.typography.labelMedium)
            }
        }
        trailing()
    }
}

@Composable
fun MacsSettingsScreen(
    controller: AppController,
    state: EngineState,
    initialOpenPairing: Boolean = false,
    onConsumedOpenPairing: () -> Unit = {},
    initialProbeMacId: String? = null,
    onConsumedProbeMacId: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val prefs by controller.preferences.collectAsState()
    val demo by controller.demoMode.collectAsState()
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    var pairing by rememberSaveable { mutableStateOf(false) }
    var selected by rememberSaveable(backend) { mutableStateOf<String?>(null) }
    var forget by remember(backend) { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(initialOpenPairing) {
        if (initialOpenPairing) {
            pairing = true
            onConsumedOpenPairing()
        }
    }
    val unified = remember { UnifiedPushTransport(context) }
    var unifiedSelected by rememberSaveable { mutableStateOf(unified.distributorPackage != null) }
    val serviceRevision = transportRevision("mqtt-service")
    val blocked = remember(serviceRevision) { controller.capabilities.wasPersistentMqttStartBlocked(context) }
    val guide = if (controller.capabilities.supportsPersistentMqtt) controller.capabilities.romKeepaliveSteps(context) else null
    val persistent = controller.capabilities.supportsPersistentMqtt && !blocked && guide?.supported != false
    Column(
        modifier.fillMaxSize().imePadding().verticalScroll(rememberScrollState())
            .padding(start = 16.dp, top = 8.dp, end = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.tab_macs), Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
            Button(onClick = { pairing = true }, shape = CircleShape) {
                Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.action_pair_mac))
            }
        }
        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (state.macs.isEmpty()) Text(stringResource(R.string.macs_empty_body))
        state.macs.values.forEach { mac ->
            TonalCard(onClick = { selected = mac.macId }) {
                MacIdentity(mac, mac.displayName, mac.transport(state.deliveryMode, persistent, unifiedSelected && !demo), Modifier.padding(16.dp)) {
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (state.macs.isNotEmpty()) {
            TextButton(onClick = { forget = true }) { Text(stringResource(R.string.macs_forget_all), color = MaterialTheme.colorScheme.error) }
        }
        if (demo) {
            TonalSectionCard(stringResource(R.string.macs_demo_title)) {
                Text(stringResource(R.string.macs_demo_active_body))
                PreferenceSwitch(stringResource(R.string.macs_demo_title), true, controller::setDemoMode)
            }
        } else {
            DeliverySetupSection(controller, state, prefs, unified, unifiedSelected, { unifiedSelected = it },
                guide, blocked, initialProbeMacId, onConsumedProbeMacId)
            TrafficSection(controller, state, prefs)
            PhoneSection(controller, prefs)
            if (controller.capabilities.supportsDirectUpdater) UpdateSection(controller)
        }
    }
    if (pairing) PairingSheet(controller, state) { pairing = false }
    state.macs[selected]?.let { mac ->
        MacSheet(controller, mac, mac.transport(state.deliveryMode, persistent, unifiedSelected && !demo)) { selected = null }
    }
    if (forget) {
        RemovalConfirmation(null, { forget = false }) {
            forget = false
            scope.launch { reportErrors(context, { failure = it }) { backend.forgetAll() } }
        }
    }
}

@Composable
private fun RemovalConfirmation(name: String?, cancel: () -> Unit, remove: () -> Unit) {
    AlertDialog(
        onDismissRequest = cancel,
        title = { Text(if (name == null) stringResource(R.string.macs_forget_all_title) else stringResource(R.string.macs_unpair_title, name)) },
        text = { Text(if (name == null) stringResource(R.string.macs_forget_all_body)
            else stringResource(R.string.macs_unpair_body)) },
        confirmButton = {
            TextButton(onClick = remove) { Text(if (name == null) stringResource(R.string.macs_forget_all) else stringResource(R.string.macs_unpair_action), color = MaterialTheme.colorScheme.error) }
        },
        dismissButton = { TextButton(onClick = cancel) { Text(stringResource(R.string.action_cancel)) } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MacSheet(controller: AppController, mac: MacRuntimeState, transport: String, close: () -> Unit) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var alias by rememberSaveable(mac.macId, mac.aliasName) { mutableStateOf(mac.aliasName.orEmpty()) }
    val dirty by rememberUpdatedState(alias.trim() != mac.aliasName.orEmpty())
    var saving by remember { mutableStateOf(false) }
    var discard by remember { mutableStateOf(false) }
    var unpair by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun run(action: suspend () -> Unit) {
        error = null
        scope.launch { reportErrors(context, { error = it }, action) }
    }
    ModalBottomSheet(
        onDismissRequest = {
            if (!saving) {
                if (dirty) discard = true else close()
            }
        },
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { next ->
                when {
                    next != SheetValue.Hidden -> true
                    saving -> false
                    dirty -> {
                        discard = true
                        false
                    }
                    else -> true
                }
            },
        ),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            MacIdentity(mac, mac.name, transport) {
                if (!dirty) TextButton(onClick = close, enabled = !saving) { Text(stringResource(R.string.action_done)) }
            }
            mac.epoch?.let { Text(stringResource(R.string.macs_epoch, it), style = MaterialTheme.typography.bodySmall) }
            mac.pushState?.let {
                val status = when (it.status) {
                    "ok" -> stringResource(R.string.delivery_probe_registered)
                    "missing", "gone" -> stringResource(R.string.delivery_not_registered)
                    else -> it.status
                }
                Text(stringResource(R.string.macs_push, status), style = MaterialTheme.typography.bodySmall)
            }
            if (!mac.caps.pushProbe) Text(stringResource(R.string.delivery_probe_update_mac, mac.displayName))
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            TonalTextField(alias, { alias = it }, enabled = !saving, singleLine = true, label = stringResource(R.string.macs_alias_label), placeholder = mac.name)
            if (dirty) Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(enabled = !saving, onClick = {
                    alias = mac.aliasName.orEmpty()
                    error = null
                }) { Text(stringResource(R.string.action_cancel)) }
                Button(enabled = !saving, onClick = {
                    saving = true
                    run {
                        try {
                            backend.setMacAlias(mac.macId, alias.trim().ifBlank { null })
                        } finally {
                            saving = false
                        }
                    }
                }) { Text(stringResource(R.string.macs_save_alias)) }
            }
            TonalChoiceMenu(stringResource(R.string.macs_device_icon), context.iconName(DeviceIcon.normalize(mac.icon)),
                listOf(null) + DeviceIcon.entries, context::iconName, { if (it == null) Icons.Rounded.Computer else deviceIconVector(it) }) {
                run { backend.setMacIcon(mac.macId, it?.id) }
            }
            SoftDivider()
            val active = mac.slot?.active == true
            Text(if (active) stringResource(R.string.macs_channel_active) else stringResource(R.string.macs_channel_inactive))
            if (mac.slot?.autoActivation == true) Text(stringResource(R.string.macs_channel_auto), style = MaterialTheme.typography.bodySmall)
            FilledTonalButton(enabled = mac.online && !active, onClick = { run { backend.takeSlot(mac.macId) } }) {
                Text(stringResource(R.string.macs_take_channel))
            }
            TextButton(onClick = { unpair = true }) { Text(stringResource(R.string.macs_unpair_action), color = MaterialTheme.colorScheme.error) }
        }
    }
    if (discard) {
        AlertDialog(
            onDismissRequest = { discard = false },
            title = { Text(stringResource(R.string.mark_discard_title)) },
            text = { Text(stringResource(R.string.macs_discard_alias)) },
            confirmButton = {
                TextButton(onClick = close) { Text(stringResource(R.string.action_discard), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { discard = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
    if (unpair) {
        RemovalConfirmation(mac.displayName, { unpair = false }) {
            unpair = false
            run {
                backend.unpairMac(mac.macId)
                close()
            }
        }
    }
}

@Composable
private fun List<TrafficRecord>.usage(): String {
    val numbers = NumberFormat.getIntegerInstance()
    val incoming = sumOf { it.bytesIn }
    val outgoing = sumOf { it.bytesOut }
    return stringResource(R.string.macs_traffic_usage,
        numbers.format(incoming.toString().toBigInteger()), numbers.format(outgoing.toString().toBigInteger()))
}

@Composable
private fun TrafficSection(controller: AppController, state: EngineState, prefs: UserPreferences) {
    val context = LocalContext.current
    val month = YearMonth.now(ZoneOffset.UTC).toString()
    val ledger = state.trafficLedger
    val records = ledger.records.filter { it.month == month }
    TonalSectionCard(stringResource(R.string.macs_traffic_title, month)) {
        Text(records.usage(), style = MaterialTheme.typography.titleSmall)
        records.groupBy { it.deviceKind to it.macId }.forEach { (key, items) ->
            val (kind, id) = key
            val name = when {
                kind == "phone" && id == ledger.localPhoneId -> stringResource(R.string.macs_this_phone)
                kind == "phone" -> items.first().macName ?: stringResource(R.string.mark_phone)
                else -> state.macs[id]?.displayName ?: items.first().macName ?: id
            }
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(name, style = MaterialTheme.typography.labelLarge)
                Text(items.usage(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (records.any { it.uncertain }) Text(stringResource(R.string.macs_traffic_estimated))
        fun label(step: TrafficReminderStep) = if (step == TrafficReminderStep.OFF) context.getString(R.string.macs_traffic_off)
            else context.getString(R.string.macs_traffic_interval, step.gb)
        TonalChoiceMenu(stringResource(R.string.macs_traffic_remind), label(prefs.trafficReminderStep), TrafficReminderStep.entries, ::label) { step ->
            controller.updatePreferences { it.copy(trafficReminderStep = step) }
        }
    }
}

@Composable
private fun PhoneSection(controller: AppController, prefs: UserPreferences) {
    val context = LocalContext.current
    var name by rememberSaveable(prefs.phoneName) { mutableStateOf(prefs.phoneName) }
    TonalSectionCard(stringResource(R.string.macs_this_device)) {
        TonalTextField(name, { name = it }, singleLine = true, label = stringResource(R.string.macs_phone_name), placeholder = stringResource(R.string.device_icon_android_phone))
        FilledTonalButton(enabled = name.trim() != prefs.phoneName,
            onClick = { controller.updatePreferences { it.copy(phoneName = name.trim()) } }) { Text(stringResource(R.string.macs_save_name)) }
        TonalChoiceMenu(stringResource(R.string.macs_device_icon), context.iconName(DeviceIcon.normalize(prefs.phoneIcon) ?: DeviceIcon.ANDROID_PHONE),
            listOf(DeviceIcon.ANDROID_PHONE, DeviceIcon.ANDROID_TABLET), context::iconName, { deviceIconVector(it) }) { icon ->
            controller.updatePreferences { it.copy(phoneIcon = icon.id) }
        }
        PreferenceSwitch(stringResource(R.string.macs_auto_advance), prefs.autoAdvance) { enabled ->
            controller.updatePreferences { it.copy(autoAdvance = enabled) }
        }
        PreferenceSwitch(stringResource(R.string.macs_demo_title), false, controller::setDemoMode)
    }
}

@Composable
private fun UpdateSection(controller: AppController) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var update by remember { mutableStateOf<DirectUpdateInfo?>(null) }
    var status by remember { mutableStateOf<String?>(null) }
    TonalSectionCard("${stringResource(R.string.app_name)} ${BuildConfig.VERSION_NAME}") {
        FilledTonalButton(enabled = !busy, onClick = {
            busy = true
            status = null
            scope.launch {
                reportErrors(context, { status = it }) {
                    update = controller.capabilities.checkDirectUpdate(BuildConfig.VERSION_NAME)
                    status = when {
                        update == null -> context.getString(R.string.macs_up_to_date)
                        update?.sha256 == null -> context.getString(R.string.macs_update_no_checksum)
                        else -> context.getString(R.string.macs_update_available, update?.version.orEmpty())
                    }
                }
                busy = false
            }
        }) { Text(stringResource(R.string.macs_check_updates)) }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        status?.let { Text(it) }
        update?.takeIf { it.sha256 != null }?.let { release ->
            Button(enabled = !busy, onClick = {
                busy = true
                scope.launch {
                    reportErrors(context, { status = it }) { controller.capabilities.installDirectUpdate(context, release) }
                    busy = false
                }
            }) { Text(stringResource(R.string.macs_download_install, release.version)) }
        }
    }
}
