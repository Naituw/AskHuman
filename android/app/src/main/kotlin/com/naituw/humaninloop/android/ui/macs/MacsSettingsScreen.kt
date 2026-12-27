package com.naituw.humaninloop.android.ui.macs

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.BuildConfig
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

internal suspend fun reportErrors(onError: (String) -> Unit, action: suspend () -> Unit) {
    try {
        action()
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        onError(e.message ?: "Could not complete the operation.")
    }
}

@Composable
internal fun PreferenceSwitch(label: String, checked: Boolean, change: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Switch(checked, change)
    }
}

private val MacRuntimeState.presence: String get() = when {
    !online -> "Offline"
    syncDeferred || !fullSynced -> "Syncing"
    else -> "Online"
}

private fun MacRuntimeState.transport(mode: DeliveryMode, persistent: Boolean): String {
    val push = pushState
    val fcm = if (push?.verified == true && push.provider == "fcm") "FCM Verified" else "FCM Unverified"
    return when {
        push?.provider == "apns" || (push?.status == "ok" && push.provider == null) -> "APNs"
        persistent && mode == DeliveryMode.HYBRID && bgMqttSupported -> "Hybrid · $fcm"
        persistent && mode == DeliveryMode.BG_MQTT && bgMqttSupported -> "Background MQTT"
        mode == DeliveryMode.FCM || (persistent && mode == DeliveryMode.HYBRID) -> fcm
        else -> "Foreground only"
    }
}

@Composable
private fun MacIdentity(
    mac: MacRuntimeState, name: String, transport: String,
    modifier: Modifier = Modifier, trailing: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val green = if (isSystemInDarkTheme()) AskHumanColors.SuccessGreenDark else AskHumanColors.SuccessGreen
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
            Icon(deviceIconVector(mac.icon), mac.icon, tint = if (mac.online) colors.primary else colors.onSurfaceVariant)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(Modifier.size(8.dp).background(if (mac.online) green else AskHumanColors.MutedSlate, CircleShape))
                Text("${mac.presence} · ${mac.pendingCount} pending", style = MaterialTheme.typography.bodySmall,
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
    modifier: Modifier = Modifier,
) {
    val prefs by controller.preferences.collectAsState()
    val demo by controller.demoMode.collectAsState()
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    var pairing by rememberSaveable { mutableStateOf(false) }
    var selected by remember(backend) { mutableStateOf<String?>(null) }
    var forget by remember(backend) { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(initialOpenPairing) {
        if (initialOpenPairing) {
            pairing = true
            onConsumedOpenPairing()
        }
    }
    val persistent = controller.capabilities.supportsPersistentMqtt
    Column(
        modifier.fillMaxSize().imePadding().verticalScroll(rememberScrollState())
            .padding(start = 16.dp, top = 8.dp, end = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Macs", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall)
            Button(onClick = { pairing = true }, shape = CircleShape) {
                Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text("Add Mac")
            }
        }
        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (state.macs.isEmpty()) Text("Pair a Mac to receive questions and manage sessions on this device.")
        state.macs.values.forEach { mac ->
            TonalCard(onClick = { selected = mac.macId }) {
                MacIdentity(mac, mac.displayName, mac.transport(state.deliveryMode, persistent), Modifier.padding(16.dp)) {
                    Icon(Icons.Rounded.ChevronRight, "Mac details", tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (state.macs.isNotEmpty()) {
            TextButton(onClick = { forget = true }) { Text("Forget all Macs", color = MaterialTheme.colorScheme.error) }
        }
        if (demo) {
            TonalSectionCard("Demo mode") {
                Text("Sample data is active. Leave demo mode to set up delivery on this phone.")
                PreferenceSwitch("Demo mode", true, controller::setDemoMode)
            }
        } else {
            DeliverySetupSection(controller, state, prefs)
            TrafficSection(controller, state, prefs)
            PhoneSection(controller, prefs)
            if (controller.capabilities.supportsDirectUpdater) UpdateSection(controller)
        }
    }
    if (pairing) PairingSheet(controller, state) { pairing = false }
    state.macs[selected]?.let { mac ->
        MacSheet(controller, mac, mac.transport(state.deliveryMode, persistent)) { selected = null }
    }
    if (forget) {
        RemovalConfirmation(null, { forget = false }) {
            forget = false
            scope.launch { reportErrors({ failure = it }) { backend.forgetAll() } }
        }
    }
}

@Composable
private fun RemovalConfirmation(name: String?, cancel: () -> Unit, remove: () -> Unit) {
    AlertDialog(
        onDismissRequest = cancel,
        title = { Text(if (name == null) "Forget all Macs?" else "Unpair $name?") },
        text = { Text(if (name == null) "This removes all pairings, drafts, history, cached files and traffic records from this phone."
            else "This removes the pairing and this Mac’s local history, drafts and cached files. Pair again to reconnect.") },
        confirmButton = {
            TextButton(onClick = remove) { Text(if (name == null) "Forget all" else "Unpair", color = MaterialTheme.colorScheme.error) }
        },
        dismissButton = { TextButton(onClick = cancel) { Text("Cancel") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MacSheet(controller: AppController, mac: MacRuntimeState, transport: String, close: () -> Unit) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    var alias by remember(mac.macId, mac.aliasName) { mutableStateOf(mac.aliasName.orEmpty()) }
    var unpair by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun run(action: suspend () -> Unit) {
        error = null
        scope.launch { reportErrors({ error = it }, action) }
    }
    ModalBottomSheet(
        onDismissRequest = close,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            MacIdentity(mac, mac.name, transport) {
                TextButton(onClick = close) { Text("Done") }
            }
            Text("Epoch · ${mac.epoch ?: "Unknown"}", style = MaterialTheme.typography.bodySmall)
            mac.pushState?.let { Text("Push · ${it.status}", style = MaterialTheme.typography.bodySmall) }
            if (!mac.caps.pushProbe) Text("Update AskHuman on this Mac for FCM verification.")
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            TonalTextField(alias, { alias = it }, singleLine = true, label = "Alias on this phone", placeholder = mac.name)
            FilledTonalButton(enabled = alias.trim() != mac.aliasName.orEmpty(), onClick = {
                run { backend.setMacAlias(mac.macId, alias.trim().ifBlank { null }) }
            }) { Text("Save alias") }
            TonalChoiceMenu("Device icon", mac.icon ?: "Default", listOf(null) + DeviceIcon.entries,
                { it?.id ?: "Use Mac default" }, { if (it == null) Icons.Rounded.Computer else deviceIconVector(it) }) {
                run { backend.setMacIcon(mac.macId, it?.id) }
            }
            SoftDivider()
            val active = mac.slot?.active == true
            Text(if (active) "Question channel · Active on this phone" else "Question channel · Inactive")
            if (mac.slot?.autoActivation == true) Text("Automatic activation enabled", style = MaterialTheme.typography.bodySmall)
            FilledTonalButton(enabled = mac.online && !active, onClick = { run { backend.takeSlot(mac.macId) } }) {
                Text("Take over question channel")
            }
            TextButton(onClick = { unpair = true }) { Text("Unpair Mac", color = MaterialTheme.colorScheme.error) }
        }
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

private fun List<TrafficRecord>.usage(): String {
    val numbers = NumberFormat.getIntegerInstance()
    val incoming = sumOf { it.bytesIn }
    val outgoing = sumOf { it.bytesOut }
    return "${numbers.format(incoming.toString().toBigInteger())} bytes in · ${numbers.format(outgoing.toString().toBigInteger())} bytes out"
}

@Composable
private fun TrafficSection(controller: AppController, state: EngineState, prefs: UserPreferences) {
    val month = YearMonth.now(ZoneOffset.UTC).toString()
    val ledger = state.trafficLedger
    val records = ledger.records.filter { it.month == month }
    TonalSectionCard("Monthly traffic · $month UTC") {
        Text(records.usage(), style = MaterialTheme.typography.titleSmall)
        records.groupBy { it.deviceKind to it.macId }.forEach { (key, items) ->
            val (kind, id) = key
            val name = when {
                kind == "phone" && id == ledger.localPhoneId -> "This phone"
                kind == "phone" -> items.first().macName ?: "Phone"
                else -> state.macs[id]?.displayName ?: items.first().macName ?: id
            }
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(name, style = MaterialTheme.typography.labelLarge)
                Text(items.usage(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (records.any { it.uncertain }) Text("Some records are estimates.")
        fun label(step: TrafficReminderStep) = if (step == TrafficReminderStep.OFF) "Off" else "${step.gb} GB"
        TonalChoiceMenu("Remind every", label(prefs.trafficReminderStep), TrafficReminderStep.entries, ::label) { step ->
            controller.updatePreferences { it.copy(trafficReminderStep = step) }
        }
    }
}

@Composable
private fun PhoneSection(controller: AppController, prefs: UserPreferences) {
    var name by remember(prefs.phoneName) { mutableStateOf(prefs.phoneName) }
    TonalSectionCard("This device") {
        TonalTextField(name, { name = it }, singleLine = true, label = "Phone display name", placeholder = "Android")
        FilledTonalButton(enabled = name.trim() != prefs.phoneName,
            onClick = { controller.updatePreferences { it.copy(phoneName = name.trim()) } }) { Text("Save name") }
        TonalChoiceMenu("Icon", prefs.phoneIcon ?: DeviceIcon.ANDROID_PHONE.id,
            listOf(DeviceIcon.ANDROID_PHONE, DeviceIcon.ANDROID_TABLET), { it.id }, { deviceIconVector(it) }) { icon ->
            controller.updatePreferences { it.copy(phoneIcon = icon.id) }
        }
        PreferenceSwitch("Auto-advance after answering", prefs.autoAdvance) { enabled ->
            controller.updatePreferences { it.copy(autoAdvance = enabled) }
        }
        PreferenceSwitch("Demo mode", false, controller::setDemoMode)
    }
}

@Composable
private fun UpdateSection(controller: AppController) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var update by remember { mutableStateOf<DirectUpdateInfo?>(null) }
    var status by remember { mutableStateOf<String?>(null) }
    TonalSectionCard("AskHuman ${BuildConfig.VERSION_NAME}") {
        FilledTonalButton(enabled = !busy, onClick = {
            busy = true
            status = null
            scope.launch {
                reportErrors({ status = it }) {
                    update = controller.capabilities.checkDirectUpdate(BuildConfig.VERSION_NAME)
                    status = when {
                        update == null -> "You’re up to date."
                        update?.sha256 == null -> "The release has no checksum. Installation is unavailable."
                        else -> "Update available · ${update?.version}"
                    }
                }
                busy = false
            }
        }) { Text("Check for updates (GitHub Releases)") }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        status?.let { Text(it) }
        update?.takeIf { it.sha256 != null }?.let { release ->
            Button(enabled = !busy, onClick = {
                busy = true
                scope.launch {
                    reportErrors({ status = it }) { controller.capabilities.installDirectUpdate(context, release) }
                    busy = false
                }
            }) { Text("Download and install ${release.version}") }
        }
    }
}
