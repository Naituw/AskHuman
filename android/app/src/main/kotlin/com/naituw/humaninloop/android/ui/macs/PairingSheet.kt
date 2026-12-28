package com.naituw.humaninloop.android.ui.macs

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BatteryChargingFull
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.NotificationsActive
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.QrScannerView
import com.naituw.humaninloop.android.platform.RomGuideInfo
import com.naituw.humaninloop.android.push.FcmPushTransport
import com.naituw.humaninloop.android.push.NotificationChannels
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.PairingStage
import com.naituw.humaninloop.mock.MockBackend
import com.naituw.humaninloop.protocol.PairCode
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PairingSheet(
    controller: AppController,
    state: EngineState,
    onOpenDelivery: (macId: String?) -> Unit = {},
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val backend = controller.backend
    val session = state.pairing
    val scope = rememberCoroutineScope()
    var showScanner by remember { mutableStateOf(false) }
    var code by remember { mutableStateOf("") }
    var submitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    fun submit(value: String) {
        error = null
        submitting = true
        showScanner = false
        code = ""
        scope.launch {
            try {
                reportErrors(context, { error = it }) { backend.startPairing(value.trim()) }
            } finally {
                submitting = false
            }
        }
    }
    fun reset(close: Boolean) {
        scope.launch {
            error = null
            reportErrors(context, { error = it }) {
                backend.cancelPairing()
                if (close) onDismiss()
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (showScanner) showScanner = false else reset(true) },
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true,
            confirmValueChange = { it != SheetValue.Hidden || !showScanner },
        ),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        val focusManager = LocalFocusManager.current
        BackHandler(enabled = showScanner) { showScanner = false }
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding().verticalScroll(rememberScrollState())
                .padding(start = 20.dp, end = 20.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.pairing_title), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                TextButton(onClick = { if (showScanner) showScanner = false else reset(true) }) {
                    Text(stringResource(when {
                        showScanner -> R.string.action_back
                        session?.stage == PairingStage.DONE -> R.string.action_done
                        else -> R.string.action_cancel
                    }))
                }
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            when (session?.stage) {
                null -> when {
                    submitting -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    showScanner -> QrScannerView(::submit, { showScanner = false }, Modifier.fillMaxWidth().height(320.dp))
                    else -> {
                        Text(stringResource(R.string.pairing_instructions),
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Button(onClick = {
                            focusManager.clearFocus()
                            error = null
                            showScanner = true
                        }, modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp), shape = CircleShape) {
                            Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(20.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.action_scan_qr))
                        }
                        val canSubmit = code.trim().startsWith(PairCode.PREFIX)
                        TonalTextField(
                            code, { error = null; code = it }, label = stringResource(R.string.action_paste_pair_code),
                            placeholder = "${PairCode.PREFIX}…", singleLine = true,
                            visualTransformation = PasswordVisualTransformation(),
                            isError = code.isNotBlank() && !canSubmit,
                            trailingIcon = {
                                if (code.isEmpty()) {
                                    IconButton(onClick = {
                                        val clipboard = context.getSystemService(ClipboardManager::class.java)
                                        code = clipboard?.primaryClip?.getItemAt(0)?.text?.toString().orEmpty().trim()
                                        error = if (code.isEmpty()) context.getString(R.string.error_action_failed) else null
                                    }) { Icon(Icons.Rounded.ContentPaste, stringResource(R.string.action_paste_pair_code)) }
                                } else {
                                    IconButton(onClick = { code = "" }) {
                                        Icon(Icons.Rounded.Close, stringResource(R.string.action_clear_all))
                                    }
                                }
                            },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                            keyboardActions = KeyboardActions(onDone = {
                                focusManager.clearFocus()
                                if (canSubmit) submit(code)
                            }),
                        )
                        FilledTonalButton(
                            onClick = { focusManager.clearFocus(); submit(code) },
                            enabled = canSubmit,
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            shape = CircleShape,
                        ) {
                            Text(stringResource(R.string.action_connect))
                        }
                    }
                }
                PairingStage.WAITING, PairingStage.SAS, PairingStage.CONFIRMING -> {
                    Text(session.macName.orEmpty(), style = MaterialTheme.typography.titleMedium)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(when (session.stage) {
                        PairingStage.WAITING -> stringResource(R.string.status_connecting)
                        PairingStage.SAS -> stringResource(R.string.pairing_waiting_mac)
                        else -> stringResource(R.string.pairing_waiting_approval)
                    })
                    (state.connection as? ConnectionState.Error)?.let {
                        Text(it.reason, color = MaterialTheme.colorScheme.error)
                        FilledTonalButton(onClick = { scope.launch { reportErrors(context, { error = it }) { backend.reconnect() } } }) {
                            Text(stringResource(R.string.action_reconnect))
                        }
                    }
                    session.sasCode?.let { sas ->
                        Surface(
                            color = MaterialTheme.colorScheme.primaryContainer,
                            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                            shape = MaterialTheme.shapes.large,
                            shadowElevation = 2.dp,
                        ) {
                            Column(
                                Modifier.fillMaxWidth().padding(20.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(stringResource(R.string.pairing_verification_code), style = MaterialTheme.typography.labelLarge)
                                Text(sas.chunked(3).joinToString(" "), fontFamily = FontFamily.Monospace,
                                    fontSize = 38.sp, lineHeight = 50.sp, letterSpacing = 3.sp,
                                    fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
                            }
                        }
                        Text(stringResource(R.string.pairing_compare_hint))
                        if (backend is MockBackend) {
                            Button(onClick = { backend.acceptPairing() }) { Text(stringResource(R.string.pairing_simulate_approve)) }
                        }
                    }
                }
                PairingStage.FAILED -> {
                    Text(stringResource(R.string.pairing_failed_title), style = MaterialTheme.typography.titleMedium)
                    Text(session.reason.orEmpty(), color = MaterialTheme.colorScheme.error)
                    Button(onClick = { reset(false) }) { Text(stringResource(R.string.action_try_again)) }
                }
                PairingStage.DONE -> PostPairingDeliverySection(
                    controller = controller,
                    state = state,
                    macId = session.macId,
                    macName = session.macName.orEmpty(),
                    onOpenDelivery = { targetMacId ->
                        scope.launch {
                            reportErrors(context, { error = it }) {
                                backend.cancelPairing()
                                onOpenDelivery(targetMacId)
                            }
                        }
                    },
                    onDone = { reset(true) },
                )
            }
        }
    }
}

private data class PairingEnvSnapshot(
    val distributors: List<String> = emptyList(),
    val fcmAvailable: Boolean = false,
    val romGuide: RomGuideInfo? = null,
    val loaded: Boolean = false,
)

private fun Context.hasNotificationPermission(): Boolean =
    Build.VERSION.SDK_INT < 33 || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

private fun distributorLabel(packageName: String): String = when {
    packageName.contains("ntfy", ignoreCase = true) -> "ntfy"
    packageName.contains("sunup", ignoreCase = true) -> "Sunup"
    packageName.contains("nextpush", ignoreCase = true) -> "NextPush"
    packageName.contains("conversations", ignoreCase = true) -> "Conversations"
    else -> packageName.substringAfterLast('.')
}

@Composable
private fun PostPairingDeliverySection(
    controller: AppController,
    state: EngineState,
    macId: String?,
    macName: String,
    onOpenDelivery: (macId: String?) -> Unit,
    onDone: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val prefs by controller.preferences.collectAsState()
    val demo by controller.demoMode.collectAsState()
    val capabilities = controller.capabilities
    val supportsPersistent = capabilities.supportsPersistentMqtt
    val pairedMac = macId?.let { state.macs[it] }
    val isDirectMac = pairedMac?.isDirect == true
    val dark = isSystemInDarkTheme()
    val green = AskHumanColors.successForeground(dark)

    var notifGranted by remember { mutableStateOf(context.hasNotificationPermission()) }
    var batteryExempt by remember { mutableStateOf(capabilities.isIgnoringBatteryOptimizations(context)) }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        notifGranted = granted || context.hasNotificationPermission()
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        notifGranted = context.hasNotificationPermission()
        batteryExempt = capabilities.isIgnoringBatteryOptimizations(context)
    }

    val unified = remember { UnifiedPushTransport(context) }
    var env by remember { mutableStateOf(PairingEnvSnapshot()) }
    LaunchedEffect(Unit) {
        env = withContext(Dispatchers.IO) {
            PairingEnvSnapshot(
                distributors = runCatching { unified.distributors() }.getOrDefault(emptyList()),
                fcmAvailable = runCatching { FcmPushTransport(context).isAvailable() }.getOrDefault(false),
                romGuide = if (supportsPersistent) capabilities.romKeepaliveSteps(context) else null,
                loaded = true,
            )
        }
    }

    val persistentSupported = supportsPersistent && env.romGuide?.supported != false
    val recommendedMode = remember(env, persistentSupported) {
        when {
            persistentSupported -> DeliveryMode.BG_MQTT
            env.distributors.isNotEmpty() -> DeliveryMode.UNIFIED_PUSH
            env.fcmAvailable -> DeliveryMode.FCM
            else -> DeliveryMode.UNIFIED_PUSH
        }
    }
    val initialMode = remember(env, persistentSupported, prefs.deliveryMode) {
        when {
            prefs.deliveryMode == DeliveryMode.BG_MQTT && persistentSupported -> DeliveryMode.BG_MQTT
            prefs.deliveryMode == DeliveryMode.UNIFIED_PUSH -> DeliveryMode.UNIFIED_PUSH
            prefs.deliveryMode == DeliveryMode.FCM && env.fcmAvailable -> DeliveryMode.FCM
            prefs.deliveryMode == DeliveryMode.HYBRID && env.fcmAvailable -> DeliveryMode.FCM
            else -> recommendedMode
        }
    }
    var selectedMode by remember(initialMode) { mutableStateOf(initialMode) }
    var applying by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    val prefsNeedsBattery = supportsPersistent &&
        (prefs.deliveryMode == DeliveryMode.BG_MQTT || prefs.deliveryMode == DeliveryMode.HYBRID)
    val alreadyHealthy = !demo && controller.backend !is MockBackend &&
        notifGranted && (!prefsNeedsBattery || batteryExempt) &&
        NotificationChannels.canPost(context, NotificationChannels.URGENT) &&
        when (prefs.deliveryMode) {
            DeliveryMode.BG_MQTT -> persistentSupported
            DeliveryMode.HYBRID -> persistentSupported && pairedMac?.fcmVerified == true
            DeliveryMode.FCM -> pairedMac?.fcmVerified == true
            DeliveryMode.UNIFIED_PUSH -> pairedMac?.unifiedPushVerified == true
            DeliveryMode.FOREGROUND_ONLY -> false
        }

    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.Rounded.CheckCircle, contentDescription = null, tint = green)
        Text(stringResource(R.string.pairing_done_message, macName), style = MaterialTheme.typography.titleMedium)
    }

    if (demo || controller.backend is MockBackend) return

    if (alreadyHealthy) {
        Text(
            stringResource(R.string.pairing_delivery_already_ready),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Button(onClick = onDone, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp), shape = CircleShape) {
            Text(stringResource(R.string.action_done))
        }
        return
    }

    if (!env.loaded) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }

    Surface(
        shape = RoundedCornerShape(18.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.pairing_delivery_title), style = MaterialTheme.typography.titleSmall)
                Text(
                    stringResource(
                        if (isDirectMac) R.string.pairing_delivery_subtitle_direct
                        else R.string.pairing_delivery_subtitle_broker,
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (persistentSupported) {
                    GuidanceModeRow(
                        title = stringResource(
                            if (isDirectMac) R.string.pairing_delivery_bg_direct_title
                            else R.string.delivery_bg_mqtt,
                        ),
                        subtitle = stringResource(
                            if (isDirectMac) R.string.pairing_delivery_bg_direct_desc
                            else R.string.pairing_delivery_bg_mqtt_desc,
                        ),
                        badge = if (recommendedMode == DeliveryMode.BG_MQTT) {
                            stringResource(R.string.pairing_delivery_recommended_badge)
                        } else null,
                        selected = selectedMode == DeliveryMode.BG_MQTT,
                        onSelect = { selectedMode = DeliveryMode.BG_MQTT },
                    )
                }
                val upBadge = when {
                    env.distributors.isNotEmpty() ->
                        stringResource(R.string.pairing_delivery_up_detected, distributorLabel(env.distributors.first()))
                    recommendedMode == DeliveryMode.UNIFIED_PUSH ->
                        stringResource(R.string.pairing_delivery_recommended_badge)
                    else -> null
                }
                GuidanceModeRow(
                    title = stringResource(R.string.delivery_unifiedpush),
                    subtitle = stringResource(R.string.pairing_delivery_up_desc),
                    badge = upBadge,
                    selected = selectedMode == DeliveryMode.UNIFIED_PUSH,
                    onSelect = { selectedMode = DeliveryMode.UNIFIED_PUSH },
                )
                if (env.fcmAvailable) {
                    GuidanceModeRow(
                        title = stringResource(R.string.delivery_fcm),
                        subtitle = stringResource(R.string.pairing_delivery_fcm_desc),
                        badge = if (recommendedMode == DeliveryMode.FCM) {
                            stringResource(R.string.pairing_delivery_recommended_badge)
                        } else null,
                        selected = selectedMode == DeliveryMode.FCM,
                        onSelect = { selectedMode = DeliveryMode.FCM },
                    )
                }
            }

            val showBatteryStep = selectedMode == DeliveryMode.BG_MQTT && supportsPersistent
            if (Build.VERSION.SDK_INT >= 33 || showBatteryStep) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (Build.VERSION.SDK_INT >= 33) {
                        if (notifGranted) {
                            PrereqDoneRow(stringResource(R.string.pairing_delivery_perm_ok), green)
                        } else {
                            FilledTonalButton(
                                onClick = { permissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS) },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Icon(Icons.Rounded.NotificationsActive, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.delivery_health_allow_notif))
                            }
                        }
                    }
                    if (showBatteryStep) {
                        if (batteryExempt) {
                            PrereqDoneRow(stringResource(R.string.pairing_delivery_battery_ok), green)
                        } else {
                            FilledTonalButton(
                                onClick = { capabilities.requestBatteryOptimizationExemption(context) },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Icon(Icons.Rounded.BatteryChargingFull, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.delivery_health_allow_battery))
                            }
                        }
                    }
                }
            }

            error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }

            val needsRomGuide = selectedMode == DeliveryMode.BG_MQTT &&
                env.romGuide != null && env.romGuide!!.supported && !prefs.romWizardCompleted
            val needsProbe = selectedMode == DeliveryMode.FCM || selectedMode == DeliveryMode.UNIFIED_PUSH

            Button(
                enabled = !applying,
                onClick = {
                    applying = true
                    error = null
                    scope.launch {
                        try {
                            NotificationChannels.create(context)
                            controller.updatePreferences { it.copy(deliveryMode = selectedMode) }
                            when (selectedMode) {
                                DeliveryMode.BG_MQTT -> {
                                    if (supportsPersistent) capabilities.startPersistentMqtt(context)
                                    if (needsRomGuide) onOpenDelivery(null) else onDone()
                                }
                                DeliveryMode.UNIFIED_PUSH -> {
                                    val first = env.distributors.firstOrNull()
                                    if (first != null && unified.distributorPackage == null) {
                                        runCatching { withContext(Dispatchers.IO) { unified.register(first) } }
                                    }
                                    onOpenDelivery(macId)
                                }
                                DeliveryMode.FCM, DeliveryMode.HYBRID -> onOpenDelivery(macId)
                                DeliveryMode.FOREGROUND_ONLY -> onDone()
                            }
                        } catch (e: Exception) {
                            error = e.message ?: context.getString(R.string.error_action_failed)
                        } finally {
                            applying = false
                        }
                    }
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = CircleShape,
            ) {
                Text(
                    stringResource(
                        when {
                            needsProbe -> R.string.pairing_delivery_enable_verify
                            needsRomGuide -> R.string.pairing_delivery_open_rom_guide
                            else -> R.string.pairing_delivery_enable_done
                        },
                    ),
                )
            }

            TextButton(
                enabled = !applying,
                onClick = onDone,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(stringResource(R.string.pairing_delivery_skip))
            }
        }
    }
}

@Composable
private fun PrereqDoneRow(label: String, tint: Color) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(Icons.Rounded.CheckCircle, null, Modifier.size(16.dp), tint = tint)
        Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun GuidanceModeRow(
    title: String,
    subtitle: String,
    badge: String?,
    selected: Boolean,
    onSelect: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(if (selected) colors.primaryContainer.copy(alpha = 0.42f) else colors.surfaceContainerLowest)
            .selectable(selected, role = Role.RadioButton, onClick = onSelect)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        RadioButton(selected = selected, onClick = null)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    title,
                    style = MaterialTheme.typography.titleSmall,
                    color = if (selected) colors.onPrimaryContainer else colors.onSurface,
                )
                if (badge != null) {
                    Surface(
                        shape = CircleShape,
                        color = colors.secondaryContainer,
                        contentColor = colors.onSecondaryContainer,
                    ) {
                        Text(
                            badge,
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
        }
    }
}
