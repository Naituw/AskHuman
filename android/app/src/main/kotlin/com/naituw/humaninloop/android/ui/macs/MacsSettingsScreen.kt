package com.naituw.humaninloop.android.ui.macs

import android.content.Context
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.platform.DirectUpdateInfo
import com.naituw.humaninloop.android.platform.RomGuideInfo
import com.naituw.humaninloop.android.ui.TabRoot
import com.naituw.humaninloop.android.ui.common.*
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.android.ui.agents.AwayModeSheet
import com.naituw.humaninloop.android.ui.agents.label
import com.naituw.humaninloop.engine.ComputerMode
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.DeviceIcon
import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.TrafficReminderStep
import com.naituw.humaninloop.store.UserPreferences
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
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

internal val MacRuntimeState.fcmVerified: Boolean
    get() = pushState?.let { it.provider == "fcm" && it.verified == true && it.status == "ok" } == true

internal val MacRuntimeState.unifiedPushVerified: Boolean
    get() = pushState?.let { it.provider == "unifiedpush" && it.verified == true && it.status == "ok" } == true

@Composable
internal fun MacRuntimeState.transport(mode: DeliveryMode, persistent: Boolean): String {
    val fcm = stringResource(if (fcmVerified) R.string.delivery_transport_fcm_verified else R.string.delivery_transport_fcm_unverified)
    val unified = stringResource(
        if (unifiedPushVerified) R.string.delivery_transport_unifiedpush_verified
        else R.string.delivery_transport_unifiedpush_unverified,
    )
    val mqtt = persistent && bgMqttSupported
    val persistentLabel = stringResource(
        if (isDirect) R.string.delivery_transport_bg_direct else R.string.delivery_transport_bg_mqtt,
    )
    return when {
        mode == DeliveryMode.UNIFIED_PUSH -> unified
        mode == DeliveryMode.HYBRID && mqtt -> "$persistentLabel · $fcm"
        mode == DeliveryMode.BG_MQTT && mqtt -> persistentLabel
        mode == DeliveryMode.FCM || mode == DeliveryMode.HYBRID -> fcm
        else -> stringResource(R.string.delivery_transport_foreground)
    }
}

@Composable
private fun MacIdentity(
    mac: MacRuntimeState, name: String, modifier: Modifier = Modifier, trailing: @Composable () -> Unit = {},
) {
    val colors = MaterialTheme.colorScheme
    val green = AskHumanColors.successForeground(isSystemInDarkTheme())
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(38.dp).background(
                if (mac.online) colors.primaryContainer else colors.surfaceContainerHigh,
                RoundedCornerShape(11.dp),
            ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(deviceIconVector(mac.icon), null, tint = if (mac.online) colors.primary else colors.onSurfaceVariant)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(Modifier.size(8.dp).background(if (mac.online) green else colors.onSurfaceVariant, CircleShape))
                val viaSuffix = when {
                    mac.isDirect -> " · ${stringResource(R.string.status_via_direct)}"
                    mac.directAccelerated -> " · ${stringResource(R.string.status_via_direct_accel)}"
                    else -> ""
                }
                val mode = if (mac.mode != ComputerMode.NORMAL) " · " + stringResource(mac.mode.label()) else ""
                Text(
                    "${mac.presence()}$viaSuffix$mode · ${stringResource(R.string.macs_pending_count, mac.pendingCount)}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                )
            }
        }
        trailing()
    }
}

private sealed interface SettingsRoute {
    data object Root : SettingsRoute
    data class Mac(val macId: String) : SettingsRoute
    data object Delivery : SettingsRoute
}

@Composable
fun MacsSettingsScreen(
    controller: AppController,
    state: EngineState,
    initialOpenPairing: Boolean = false,
    onConsumedOpenPairing: () -> Unit = {},
    initialProbeMacId: String? = null,
    onConsumedProbeMacId: () -> Unit = {},
    popToRootTick: Int = 0,
    compactBottomBar: (@Composable () -> Unit)? = null,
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
    val serviceRevision = transportRevision("mqtt-service")
    val blocked = remember(serviceRevision) { controller.capabilities.wasPersistentMqttStartBlocked(context) }
    val guide = if (controller.capabilities.supportsPersistentMqtt) controller.capabilities.romKeepaliveSteps(context) else null
    val persistent = controller.capabilities.supportsPersistentMqtt && !blocked && guide?.supported != false
    var delivery by rememberSaveable(backend) { mutableStateOf(initialProbeMacId != null) }
    var pairingProbeMacId by rememberSaveable(backend) { mutableStateOf<String?>(null) }
    LaunchedEffect(initialProbeMacId) {
        if (initialProbeMacId != null) delivery = true
    }
    val mac = state.macs[selected]
    val settingsStack = remember(delivery, mac?.macId) {
        when {
            delivery -> listOf(SettingsRoute.Root, SettingsRoute.Delivery)
            mac != null -> listOf(SettingsRoute.Root, SettingsRoute.Mac(mac.macId))
            else -> listOf(SettingsRoute.Root)
        }
    }
    val scroll = rememberScrollState()
    val reduceMotion = AskHumanMotion.reduceMotion()
    fun leaveDelivery() {
        delivery = false
        pairingProbeMacId = null
        if (initialProbeMacId != null) onConsumedProbeMacId()
    }
    LaunchedEffect(popToRootTick) {
        if (popToRootTick > 0) {
            if (delivery) leaveDelivery()
            else if (mac == null) selected = null
        }
    }
    BackHandler(delivery, onBack = ::leaveDelivery)
    PushPopHost(
        stack = settingsStack,
        reduceMotion = reduceMotion,
        modifier = modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
    ) { current, isActive ->
        when (current) {
            is SettingsRoute.Mac -> {
                val liveDevice = state.macs[current.macId]
                var cachedDevice by remember(current.macId) { mutableStateOf(liveDevice) }
                if (liveDevice != null) cachedDevice = liveDevice
                cachedDevice?.let { device ->
                    MacDetailSubScreen(
                        controller, state, device, device.transport(state.deliveryMode, persistent),
                        popToRootTick, active = isActive,
                    ) { selected = null }
                }
            }
            SettingsRoute.Delivery -> DeliverySetupSubScreen(
                controller, state, prefs, unified,
                guide, blocked, initialProbeMacId ?: pairingProbeMacId,
                {
                    pairingProbeMacId = null
                    onConsumedProbeMacId()
                },
                demo, ::leaveDelivery,
            )
            SettingsRoute.Root -> TabRoot(compactBottomBar) {
                Column(Modifier.fillMaxSize().imePadding()) {
                    CalmTopBar(title = { Text(stringResource(R.string.tab_macs), style = MaterialTheme.typography.titleLarge) })
                    Column(
                        Modifier.fillMaxWidth().verticalScroll(scroll)
                            .padding(start = 12.dp, end = 12.dp, bottom = 24.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        SettingsSection(R.string.macs_section_paired) {
                            GroupedListCard {
                                state.macs.values.forEach { device ->
                                    MacIdentity(
                                        device, device.displayName,
                                        Modifier.clickable { selected = device.macId }.padding(horizontal = 14.dp, vertical = 10.dp),
                                    ) {
                                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                    GroupedListDivider(leadingInset = 64.dp)
                                }
                                Row(
                                    Modifier.fillMaxWidth().heightIn(min = 50.dp).clickable { pairing = true }.padding(horizontal = 14.dp),
                                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                                        Icon(Icons.Rounded.AddCircleOutline, null, tint = MaterialTheme.colorScheme.primary)
                                    }
                                    Text(stringResource(R.string.action_pair_mac), color = MaterialTheme.colorScheme.primary)
                                }
                            }
                            if (state.macs.isEmpty()) Text(
                                stringResource(R.string.macs_empty_body), Modifier.padding(6.dp),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        SettingsSection(R.string.macs_section_delivery) {
                            if (demo) {
                                CalmNoticeRow(Icons.Rounded.Info, MaterialTheme.colorScheme.onSurfaceVariant,
                                    stringResource(R.string.macs_demo_active_body))
                            } else {
                                DeliverySummaryRow(controller, state, prefs.deliveryMode, persistent, unified) {
                                    delivery = true
                                }
                            }
                        }
                        SettingsSection(R.string.macs_section_general) { PhoneSection(controller, prefs, demo) }
                        if (state.macs.values.any { !it.isDirect } || state.trafficLedger.records.isNotEmpty()) {
                            TrafficSection(controller, state, prefs)
                        }
                        SettingsSection(R.string.macs_section_about) {
                            AboutSection(controller, demo, state.macs.isNotEmpty()) { forget = true }
                        }
                    }
                }
            }
        }
    }
    if (pairing) PairingSheet(
        controller = controller,
        state = state,
        onOpenDelivery = { targetMacId ->
            pairing = false
            pairingProbeMacId = targetMacId
            delivery = true
        },
        onDismiss = { pairing = false },
    )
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

@Composable
private fun SettingsSection(title: Int, content: @Composable ColumnScope.() -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        CalmSectionTitle(stringResource(title))
        content()
    }
}

@Composable
private fun SettingsPageBar(title: String, back: () -> Unit) {
    CalmTopBar(
        title = {
            Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
        },
        navigationIcon = {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back)) }
        },
    )
}

@Composable
private fun DeliverySetupSubScreen(
    controller: AppController, state: EngineState, prefs: UserPreferences,
    unified: UnifiedPushTransport,
    guide: RomGuideInfo?, blocked: Boolean, initialProbeMacId: String?, onConsumedProbeMacId: () -> Unit,
    demo: Boolean, back: () -> Unit,
) {
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding()) {
        SettingsPageBar(stringResource(R.string.macs_section_delivery), back)
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (demo) {
                Text(stringResource(R.string.macs_demo_active_body))
                PreferenceSwitch(stringResource(R.string.macs_demo_title), true, controller::setDemoMode)
            } else {
                DeliverySetupSection(controller, state, prefs, unified,
                    guide, blocked, initialProbeMacId, onConsumedProbeMacId)
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MacDetailSubScreen(
    controller: AppController, state: EngineState, mac: MacRuntimeState, transport: String, popToRootTick: Int, active: Boolean, close: () -> Unit,
) {
    val backend = controller.backend
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val focusManager = LocalFocusManager.current
    var showMode by rememberSaveable(mac.macId) { mutableStateOf(false) }
    if (showMode && active) AwayModeSheet(controller, state, mac.macId) { showMode = false }
    var alias by rememberSaveable(mac.macId, mac.aliasName) { mutableStateOf(mac.aliasName.orEmpty()) }
    val dirty = alias.trim() != mac.aliasName.orEmpty()
    var saving by remember { mutableStateOf(false) }
    var discard by remember { mutableStateOf(false) }
    var unpair by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun run(action: suspend () -> Unit) {
        error = null
        scope.launch { reportErrors(context, { error = it }, action) }
    }
    fun saveAlias() {
        focusManager.clearFocus()
        alias = alias.trim()
        if (!dirty) return
        saving = true
        run {
            try {
                backend.setMacAlias(mac.macId, alias.ifBlank { null })
            } finally {
                saving = false
            }
        }
    }
    fun back() {
        if (saving) return
        focusManager.clearFocus()
        if (dirty) discard = true else close()
    }
    var lastHandledPopTick by remember(mac.macId) { mutableIntStateOf(popToRootTick) }
    LaunchedEffect(popToRootTick) {
        if (popToRootTick != lastHandledPopTick) {
            lastHandledPopTick = popToRootTick
            back()
        }
    }
    BackHandler(enabled = active) { back() }
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding()) {
        SettingsPageBar(mac.displayName, ::back)
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            GroupedListCard {
                MacIdentity(mac, mac.name, Modifier.padding(14.dp))
                GroupedListDivider()
                Column(Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                    TonalTextField(
                        alias, { alias = it }, enabled = !saving, singleLine = true,
                        label = stringResource(R.string.macs_alias_label), placeholder = mac.name,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { saveAlias() }),
                    )
                    if (dirty) FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        TextButton(enabled = !saving, onClick = {
                            focusManager.clearFocus()
                            alias = mac.aliasName.orEmpty()
                            error = null
                        }) { Text(stringResource(R.string.action_cancel)) }
                        TextButton(enabled = !saving, onClick = ::saveAlias) { Text(stringResource(R.string.macs_save_alias)) }
                    }
                }
                GroupedListDivider()
                SettingsChoiceRow<DeviceIcon?>(
                    stringResource(R.string.macs_device_icon), DeviceIcon.normalize(mac.icon),
                    listOf(null) + DeviceIcon.entries, context::iconName,
                    { if (it == null) Icons.Rounded.Computer else deviceIconVector(it) },
                ) { icon -> run { backend.setMacIcon(mac.macId, icon?.id) } }
            }
            GroupedListCard {
                val active = mac.slot?.active == true
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(stringResource(if (active) R.string.macs_channel_active else R.string.macs_channel_inactive))
                    if (mac.slot?.autoActivation == true) Text(
                        stringResource(R.string.macs_channel_auto),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (mac.caps.away) {
                    GroupedListDivider()
                    TextButton(
                        enabled = mac.online, onClick = { showMode = true },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        contentPadding = PaddingValues(horizontal = 14.dp),
                    ) {
                        Text(stringResource(R.string.mode_question), Modifier.weight(1f))
                        Text(stringResource(mac.mode.label()))
                    }
                }
                if (!active) {
                    GroupedListDivider()
                    TextButton(
                        enabled = mac.online, onClick = { run { backend.takeSlot(mac.macId) } },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
                    ) {
                        Text(stringResource(R.string.macs_take_channel), textAlign = TextAlign.Center)
                    }
                }
            }
            SettingsSection(R.string.macs_section_delivery) {
                GroupedListCard {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(transport, style = MaterialTheme.typography.titleSmall)
                        val route = when {
                            mac.isDirect && !mac.directAddress.isNullOrBlank() ->
                                stringResource(R.string.macs_connection_direct_host, mac.directAddress!!)
                            mac.isDirect -> stringResource(R.string.macs_connection_direct)
                            mac.directAccelerated && !mac.directAddress.isNullOrBlank() ->
                                stringResource(R.string.macs_connection_broker_direct, mac.directAddress!!)
                            else -> stringResource(R.string.macs_connection_broker)
                        }
                        Text(route, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        mac.pushState?.let {
                            val status = when (it.status) {
                                "ok" -> stringResource(R.string.delivery_probe_registered)
                                "missing", "gone" -> stringResource(R.string.delivery_not_registered)
                                else -> it.status
                            }
                            Text(stringResource(R.string.macs_push, status), style = MaterialTheme.typography.bodySmall)
                        }
                        if (!mac.caps.pushProbe) Text(
                            stringResource(R.string.delivery_probe_update_mac, mac.displayName),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            GroupedListCard {
                TextButton(onClick = { unpair = true }, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.macs_unpair_action), color = MaterialTheme.colorScheme.error)
                }
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
    if (discard) {
        AlertDialog(
            onDismissRequest = { discard = false },
            title = { Text(stringResource(R.string.mark_discard_title)) },
            text = { Text(stringResource(R.string.macs_discard_alias)) },
            confirmButton = {
                TextButton(onClick = { discard = false; close() }) { Text(stringResource(R.string.action_discard), color = MaterialTheme.colorScheme.error) }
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
private fun <T> SettingsChoiceRow(
    label: String, selected: T, choices: List<T>, display: (T) -> String,
    icon: ((T) -> ImageVector)? = null, onSelect: (T) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable { expanded = true }.padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(label, Modifier.weight(1f))
        Row(
            Modifier.widthIn(max = 180.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        ) {
            if (icon != null) Icon(icon(selected), null, Modifier.size(20.dp), MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                display(selected),
                textAlign = TextAlign.End,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Box {
            Icon(Icons.Rounded.KeyboardArrowDown, null, Modifier.size(18.dp), MaterialTheme.colorScheme.onSurfaceVariant)
            DropdownMenu(expanded, onDismissRequest = { expanded = false }) {
                choices.forEach { choice ->
                    DropdownMenuItem(
                        text = { Text(display(choice)) },
                        leadingIcon = if (icon != null) ({ Icon(icon(choice), null) }) else null,
                        trailingIcon = { if (selected == choice) Icon(Icons.Rounded.Check, null) },
                        onClick = { expanded = false; onSelect(choice) },
                    )
                }
            }
        }
    }
}

@Composable
private fun List<TrafficRecord>.usage(): String {
    val context = LocalContext.current
    return stringResource(
        R.string.macs_traffic_summary,
        Formatter.formatShortFileSize(context, sumOf { it.bytesIn }.toLong()),
        Formatter.formatShortFileSize(context, sumOf { it.bytesOut }.toLong()),
    )
}

@Composable
private fun TrafficSection(controller: AppController, state: EngineState, prefs: UserPreferences) {
    val context = LocalContext.current
    val month = YearMonth.now(ZoneOffset.UTC).toString()
    val ledger = state.trafficLedger
    val records = ledger.records.filter { it.month == month }
    var expanded by rememberSaveable(month) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        CalmSectionTitle(stringResource(R.string.macs_traffic_title, month))
        GroupedListCard(Modifier.animateContentSize()) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 52.dp)
                    .clickable(enabled = records.isNotEmpty()) { expanded = !expanded }.padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Rounded.SwapVert, null, tint = MaterialTheme.colorScheme.primary)
                Text(records.usage(), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                if (records.isNotEmpty()) Icon(
                    if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    stringResource(if (expanded) R.string.action_collapse else R.string.action_expand),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (expanded) records.groupBy { it.deviceKind to it.macId }.forEach { (key, items) ->
                val (kind, id) = key
                val name = when {
                    kind == "phone" && id == ledger.localPhoneId -> stringResource(R.string.macs_this_phone)
                    kind == "phone" -> items.first().macName ?: stringResource(R.string.mark_phone)
                    else -> state.macs[id]?.displayName ?: items.first().macName ?: id
                }
                GroupedListDivider()
                Column(Modifier.padding(horizontal = 14.dp, vertical = 9.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(name, style = MaterialTheme.typography.labelLarge)
                    Text(items.usage(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (records.any { it.uncertain }) Text(
                stringResource(R.string.macs_traffic_estimated), Modifier.padding(horizontal = 14.dp).padding(bottom = 8.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            GroupedListDivider()
            fun label(step: TrafficReminderStep) = if (step == TrafficReminderStep.OFF) context.getString(R.string.macs_traffic_off)
                else context.getString(R.string.macs_traffic_interval, step.gb)
            SettingsChoiceRow(stringResource(R.string.macs_traffic_remind), prefs.trafficReminderStep, TrafficReminderStep.entries, ::label) { step ->
                controller.updatePreferences { it.copy(trafficReminderStep = step) }
            }
        }
    }
}

@Composable
private fun PhoneSection(controller: AppController, prefs: UserPreferences, demo: Boolean) {
    val context = LocalContext.current
    val focusManager = LocalFocusManager.current
    var name by rememberSaveable(prefs.phoneName) { mutableStateOf(prefs.phoneName) }
    var focused by remember { mutableStateOf(false) }
    fun saveName() {
        val trimmed = name.trim()
        name = trimmed
        if (trimmed != prefs.phoneName) controller.updatePreferences { it.copy(phoneName = trimmed) }
    }
    GroupedListCard {
        Box(Modifier.padding(horizontal = 14.dp, vertical = 2.dp)) {
            PreferenceSwitch(stringResource(R.string.macs_auto_advance), prefs.autoAdvance) { enabled ->
                controller.updatePreferences { it.copy(autoAdvance = enabled) }
            }
        }
        GroupedListDivider()
        TonalTextField(
            value = name, onValueChange = { name = it }, singleLine = true,
            label = stringResource(R.string.macs_phone_name),
            placeholder = stringResource(R.string.device_icon_android_phone),
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp).onFocusChanged {
                if (focused && !it.isFocused) saveName()
                focused = it.isFocused
            },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus() }),
            trailingIcon = {
                if (name.trim() != prefs.phoneName) IconButton(onClick = {
                    if (focused) focusManager.clearFocus() else saveName()
                }) {
                    Icon(Icons.Rounded.Check, stringResource(R.string.macs_save_name), tint = MaterialTheme.colorScheme.primary)
                }
            },
        )
        GroupedListDivider()
        SettingsChoiceRow<DeviceIcon>(
            stringResource(R.string.macs_device_icon), DeviceIcon.normalize(prefs.phoneIcon) ?: DeviceIcon.ANDROID_PHONE,
            listOf(DeviceIcon.ANDROID_PHONE, DeviceIcon.ANDROID_TABLET), context::iconName, { deviceIconVector(it) },
        ) { icon -> controller.updatePreferences { it.copy(phoneIcon = icon.id) } }
        if (demo) {
            GroupedListDivider()
            Box(Modifier.padding(horizontal = 14.dp, vertical = 2.dp)) {
                PreferenceSwitch(stringResource(R.string.macs_demo_title), true, controller::setDemoMode)
            }
        }
    }
}

@Composable
private fun AboutSection(controller: AppController, demo: Boolean, paired: Boolean, forget: () -> Unit) {
    GroupedListCard {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.macs_version_label), Modifier.weight(1f))
            Text(BuildConfig.VERSION_NAME, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (controller.capabilities.supportsDirectUpdater) {
            GroupedListDivider()
            UpdateSection(controller)
        }
        if (!demo) {
            GroupedListDivider()
            Box(Modifier.padding(horizontal = 14.dp, vertical = 2.dp)) {
                PreferenceSwitch(stringResource(R.string.macs_demo_title), false, controller::setDemoMode)
            }
        }
        if (paired) {
            GroupedListDivider()
            Row(
                Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(onClick = forget).padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.macs_forget_all), color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

@Composable
private fun UpdateSection(controller: AppController) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var update by remember { mutableStateOf<DirectUpdateInfo?>(null) }
    var status by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 50.dp).clickable(enabled = !busy) {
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
        }, verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.macs_check_updates), Modifier.weight(1f), color = MaterialTheme.colorScheme.primary)
            Icon(Icons.Rounded.SystemUpdate, null, Modifier.size(20.dp), MaterialTheme.colorScheme.primary)
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        status?.let { Text(it, Modifier.padding(bottom = 8.dp), style = MaterialTheme.typography.bodySmall) }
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
