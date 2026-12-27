package com.naituw.humaninloop.android.ui.macs

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.naituw.humaninloop.android.AppController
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
    val backend = controller.backend
    val session = state.pairing
    val scope = rememberCoroutineScope()
    var scan by remember { mutableStateOf(false) }
    var code by remember { mutableStateOf("") }
    var submitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    fun submit(value: String) {
        submitting = true
        scan = false
        code = ""
        scope.launch {
            try {
                reportErrors({ error = it }) { backend.startPairing(value.trim()) }
            } finally {
                submitting = false
            }
        }
    }
    fun reset(close: Boolean) {
        scope.launch {
            error = null
            reportErrors({ error = it }) {
                backend.cancelPairing()
                if (close) onDismiss()
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { reset(true) },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        Column(
            Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState())
                .padding(start = 20.dp, end = 20.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Pair a Mac", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                TextButton(onClick = { reset(true) }) { Text(if (session?.stage == PairingStage.DONE) "Done" else "Cancel") }
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            when (session?.stage) {
                null -> when {
                    submitting -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    scan -> QrScannerView(::submit, { scan = false }, Modifier.fillMaxWidth().height(320.dp))
                    else -> {
                        Text("On your Mac, open AskHuman Settings → Remote control → Multi-Device Interconnect.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Button(onClick = { scan = true }, modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp), shape = CircleShape) {
                            Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(20.dp))
                            Spacer(Modifier.width(8.dp))
                            Text("Scan QR code")
                        }
                        TonalTextField(
                            code, { code = it }, label = "Paste pairing code",
                            placeholder = "${PairCode.PREFIX}…", singleLine = true,
                            visualTransformation = PasswordVisualTransformation(),
                            isError = code.isNotBlank() && !code.trim().startsWith(PairCode.PREFIX),
                        )
                        FilledTonalButton(
                            onClick = { submit(code) },
                            enabled = code.trim().startsWith(PairCode.PREFIX),
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            shape = CircleShape,
                        ) {
                            Text("Connect")
                        }
                    }
                }
                PairingStage.WAITING, PairingStage.SAS, PairingStage.CONFIRMING -> {
                    Text(session.macName.orEmpty(), style = MaterialTheme.typography.titleMedium)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(when (session.stage) {
                        PairingStage.WAITING -> "Connecting…"
                        PairingStage.SAS -> "Waiting for the Mac to receive your request…"
                        else -> "Waiting for approval on your Mac…"
                    })
                    (state.connection as? ConnectionState.Error)?.let {
                        Text(it.reason, color = MaterialTheme.colorScheme.error)
                        FilledTonalButton(onClick = { scope.launch { reportErrors({ error = it }) { backend.reconnect() } } }) {
                            Text("Reconnect")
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
                                Text("Verification code", style = MaterialTheme.typography.labelLarge)
                                Text(sas.chunked(3).joinToString(" "), fontFamily = FontFamily.Monospace,
                                    fontSize = 38.sp, lineHeight = 50.sp, letterSpacing = 3.sp,
                                    fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
                            }
                        }
                        Text("Compare all six digits. Approve on the Mac only if the codes match. Otherwise, cancel.")
                        if (backend is MockBackend) {
                            Button(onClick = { backend.acceptPairing() }) { Text("Simulate Mac approval") }
                        }
                    }
                }
                PairingStage.FAILED -> {
                    Text("Pairing failed", style = MaterialTheme.typography.titleMedium)
                    Text(session.reason.orEmpty(), color = MaterialTheme.colorScheme.error)
                    Button(onClick = { reset(false) }) { Text("Try again") }
                }
                PairingStage.DONE -> Text("Paired with ${session.macName.orEmpty()}.", style = MaterialTheme.typography.titleMedium)
            }
        }
    }
}
