package com.naituw.humaninloop.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.windowsizeclass.ExperimentalMaterial3WindowSizeClassApi
import androidx.compose.material3.windowsizeclass.calculateWindowSizeClass
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.ui.RootScaffold
import com.naituw.humaninloop.android.ui.theme.AskHumanTheme
import com.naituw.humaninloop.android.webview.WebViewPool

/**
 * FragmentActivity host required by androidx.biometric.BiometricPrompt on Android 10+.
 * Drives foreground/background presence transitions and single-consumption notification deep links.
 */
class MainActivity : FragmentActivity() {
    private lateinit var controller: AppController

    private val requestNotifications = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { /* Delivery health UI reads live permission state directly. */ }

    @OptIn(ExperimentalMaterial3WindowSizeClassApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        controller = AppController.get(this)
        controller.ensureStarted()
        // Only consume launch notification extras on fresh creation so rotation/theme recreation never replays stale taps.
        if (savedInstanceState == null) {
            handleNotificationIntent(intent)
        }
        maybeRequestNotifications()

        setContent {
            val windowSizeClass = calculateWindowSizeClass(this)
            AskHumanTheme {
                val ready by controller.ready.collectAsState()
                val error by controller.vaultError.collectAsState()
                when {
                    ready -> RootScaffold(controller = controller, windowSizeClass = windowSizeClass)
                    error != null -> AlertDialog(
                        onDismissRequest = { finish() },
                        text = { Text(error.orEmpty()) },
                        confirmButton = {
                            TextButton(onClick = controller::ensureStarted) { Text(stringResource(R.string.action_retry)) }
                        },
                        dismissButton = {
                            if (controller.canResetVault) {
                                TextButton(onClick = controller::resetVaultAndRetry) {
                                    Text(stringResource(R.string.macs_forget_all))
                                }
                            }
                        },
                    )
                    else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator()
                    }
                }
            }
        }
        // Defer WebView prewarming until after the first Compose frame renders.
        window.decorView.post {
            if (!isDestroyed) WebViewPool.prewarm(this)
        }
    }

    override fun onStart() {
        super.onStart()
        controller.onForegroundChanged(true)
    }

    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations) {
            controller.onForegroundChanged(false)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleNotificationIntent(intent)
    }

    private fun handleNotificationIntent(intent: Intent?) {
        val extras = intent?.extras ?: return
        val macId = extras.getString(AndroidNotificationPresenter.EXTRA_MAC_ID) ?: return
        val requestId = extras.getString(AndroidNotificationPresenter.EXTRA_REQUEST_ID)
        val agentKey = extras.getString(AndroidNotificationPresenter.EXTRA_AGENT_KEY)
        val kind = extras.getString(AndroidNotificationPresenter.EXTRA_KIND)
        when {
            kind == "probe" -> controller.postDeepLink(DeepLinkTarget.DeliveryProbe(macId))
            !requestId.isNullOrBlank() -> controller.postDeepLink(DeepLinkTarget.Request(macId, requestId))
            !agentKey.isNullOrBlank() -> controller.postDeepLink(DeepLinkTarget.Agent(macId, agentKey))
            else -> return
        }
        intent.removeExtra(AndroidNotificationPresenter.EXTRA_MAC_ID)
        intent.removeExtra(AndroidNotificationPresenter.EXTRA_REQUEST_ID)
        intent.removeExtra(AndroidNotificationPresenter.EXTRA_AGENT_KEY)
        intent.removeExtra(AndroidNotificationPresenter.EXTRA_KIND)
    }

    private fun maybeRequestNotifications() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (!granted) {
            requestNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}
