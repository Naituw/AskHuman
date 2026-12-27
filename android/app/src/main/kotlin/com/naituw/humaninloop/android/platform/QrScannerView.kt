package com.naituw.humaninloop.android.platform

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BinaryBitmap
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.protocol.PairCode
import java.util.concurrent.Executors

@Composable
fun QrScannerView(
    onPairCode: (String) -> Unit,
    onManualPaste: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val camera = Manifest.permission.CAMERA
    fun granted() = context.checkSelfPermission(camera) == PackageManager.PERMISSION_GRANTED
    var permission by remember { mutableStateOf(granted()) }
    var unavailable by remember { mutableStateOf(false) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { permission = it }
    LaunchedEffect(Unit) { if (!permission) launcher.launch(camera) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { permission = granted() }

    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        when {
            !permission -> Button(onClick = { launcher.launch(camera) }) { Text(context.getString(R.string.qr_allow_camera)) }
            unavailable -> Text(context.getString(R.string.qr_no_camera))
            else -> CameraPreview(Modifier.fillMaxWidth().weight(1f), onPairCode) { unavailable = true }
        }
        TextButton(onClick = onManualPaste) { Text(context.getString(R.string.qr_manual_paste)) }
    }
}

@Composable
private fun CameraPreview(modifier: Modifier, onPairCode: (String) -> Unit, onUnavailable: () -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val view = remember(context) { PreviewView(context) }
    val onResult by rememberUpdatedState(onPairCode)
    val onFailure by rememberUpdatedState(onUnavailable)
    AndroidView(factory = { view }, modifier = modifier)
    DisposableEffect(owner, view) {
        val main = context.mainExecutor
        val executor = Executors.newSingleThreadExecutor()
        val future = ProcessCameraProvider.getInstance(context)
        val preview = Preview.Builder().build().apply { setSurfaceProvider(view.surfaceProvider) }
        val analysis = ImageAnalysis.Builder()
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
            .build()
        var provider: ProcessCameraProvider? = null
        var disposed = false
        var delivered = false
        val reader = QRCodeReader()
        analysis.setAnalyzer(executor) { image ->
            try {
                val text = readCode(reader, image) ?: return@setAnalyzer
                main.execute {
                    if (!disposed && !delivered) {
                        delivered = true
                        analysis.clearAnalyzer()
                        onResult(text)
                    }
                }
            } finally {
                image.close()
            }
        }
        future.addListener({
            if (!disposed) {
                try {
                    val cameras = future.get()
                    provider = cameras
                    val selector = if (cameras.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA)) {
                        CameraSelector.DEFAULT_BACK_CAMERA
                    } else CameraSelector.DEFAULT_FRONT_CAMERA
                    cameras.bindToLifecycle(owner, selector, preview, analysis)
                } catch (_: Exception) {
                    onFailure()
                }
            }
        }, main)
        onDispose {
            disposed = true
            analysis.clearAnalyzer()
            provider?.unbind(analysis, preview)
            executor.shutdown()
        }
    }
}

private fun readCode(reader: QRCodeReader, image: ImageProxy): String? {
    // YUV_420_888 has a one-byte Y pixel stride. Preserve the device's row padding.
    val plane = image.planes[0]
    val buffer = plane.buffer
    val pixels = ByteArray(buffer.remaining())
    buffer.get(pixels)
    val source = PlanarYUVLuminanceSource(
        pixels, plane.rowStride, image.height, 0, 0, image.width, image.height, false,
    )
    return try {
        reader.decode(BinaryBitmap(HybridBinarizer(source))).text.trim().takeIf { it.startsWith(PairCode.PREFIX) }
    } catch (_: ReaderException) {
        null
    } finally {
        reader.reset()
    }
}
