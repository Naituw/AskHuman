package com.naituw.humaninloop.android.ui.macs

import android.content.ClipboardManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.QrScannerView
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.PairingStage
import com.naituw.humaninloop.mock.MockBackend
import com.naituw.humaninloop.protocol.PairCode
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PairingSheet(controller: AppController, state: EngineState, onDismiss: () -> Unit) {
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
                PairingStage.DONE -> Text(stringResource(R.string.pairing_done_message, session.macName.orEmpty()), style = MaterialTheme.typography.titleMedium)
            }
        }
    }
}
