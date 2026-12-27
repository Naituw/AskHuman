package com.naituw.humaninloop.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.windowsizeclass.ExperimentalMaterial3WindowSizeClassApi
import androidx.compose.material3.windowsizeclass.calculateWindowSizeClass
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.ui.RootScaffold
import com.naituw.humaninloop.android.ui.theme.AskHumanTheme
import com.naituw.humaninloop.android.webview.WebViewPool

/**
 * FragmentActivity host required by androidx.biometric.BiometricPrompt on Android 10+.
 * Drives foreground/background presence transitions and notification deep links.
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
        WebViewPool.prewarm(this)
        handleNotificationIntent(intent)
        maybeRequestNotifications()

        setContent {
            val windowSizeClass = calculateWindowSizeClass(this)
            AskHumanTheme {
                RootScaffold(
                    controller = controller,
                    windowSizeClass = windowSizeClass,
                )
            }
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
        when {
            !requestId.isNullOrBlank() -> controller.postDeepLink(DeepLinkTarget.Request(macId, requestId))
            !agentKey.isNullOrBlank() -> controller.postDeepLink(DeepLinkTarget.Agent(macId, agentKey))
        }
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
