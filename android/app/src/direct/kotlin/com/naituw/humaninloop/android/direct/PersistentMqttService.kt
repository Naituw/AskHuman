package com.naituw.humaninloop.android.direct

import android.annotation.SuppressLint
import android.app.ForegroundServiceStartNotAllowedException
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.PowerManager
import android.provider.Settings
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.platform.FlavorCapabilitiesProvider
import com.naituw.humaninloop.android.push.NotificationChannels
import com.naituw.humaninloop.android.push.mainActivityIntent
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class PersistentMqttService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java)!! }
    private var activeNet: Network? = null
    private var started = false
    private var backend: RemoteBackend? = null
    private var connection: ConnectionState = ConnectionState.Connecting

    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (network == activeNet) return
            val switching = activeNet != null
            activeNet = network
            BackgroundMqttHost.online.value = true
            // An offline connect resumes immediately. A live socket needs a new route.
            if (switching) reconnect() else refresh()
        }

        override fun onLost(network: Network) {
            if (network != activeNet) return
            activeNet = null
            BackgroundMqttHost.online.value = false
            // Drop the old socket. PhoneEngine's next connect waits on the online gate.
            reconnect()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        NotificationChannels.create(this)
        val notification = statusNotification()
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            } else {
                startForeground(ID, notification)
            }
        } catch (error: IllegalStateException) {
            if (Build.VERSION.SDK_INT < 31 || error !is ForegroundServiceStartNotAllowedException) throw error
            recordStartBlocked(this, true)
            stopSelf()
            return START_NOT_STICKY
        }
        recordStartBlocked(this, false)
        if (intent?.action == ACTION_STOP) {
            stop(this)
            return START_NOT_STICKY
        }
        if (!started) {
            started = true
            activeNet = connectivity.activeNetwork
            BackgroundMqttHost.online.value = activeNet != null
            BackgroundMqttHost.acquireForFrame = ::acquireForFrame
            connectivity.registerDefaultNetworkCallback(networks, Handler(mainLooper))
            scope.launch {
                val engine = withContext(Dispatchers.IO) { BackgroundMqttHost.get(applicationContext) }
                backend = engine
                engine.start()
                val mode = engine.state.value.deliveryMode
                if (intent?.action == ACTION_ENABLE && mode !in persistentModes) {
                    engine.setDeliveryMode(if (mode == DeliveryMode.FCM) DeliveryMode.HYBRID else DeliveryMode.BG_MQTT)
                }
                if (intent?.action == ACTION_RECONNECT) reconnect(manual = true)
                engine.state.map { Triple(it.connection, it.deliveryMode, it.foreground) }
                    .distinctUntilChanged().collect { (state, delivery, _) ->
                        if (delivery !in persistentModes) {
                            stopSelf()
                        } else {
                            connection = state
                            refresh()
                        }
                    }
            }
        } else if (intent?.action == ACTION_RECONNECT) {
            reconnect(manual = true)
        }
        return START_STICKY
    }

    private fun reconnect(manual: Boolean = false) {
        if (!manual && (connection as? ConnectionState.Error)?.permanent == true) return
        connection = ConnectionState.Connecting
        refresh()
        val engine = backend ?: return
        scope.launch { engine.reconnect() }
    }

    override fun onDestroy() {
        scope.cancel()
        if (started) {
            connectivity.unregisterNetworkCallback(networks)
            BackgroundMqttHost.acquireForFrame = null
            BackgroundMqttHost.online.value = true
        }
        super.onDestroy()
    }

    private fun acquireForFrame(): AutoCloseable {
        val power = getSystemService(PowerManager::class.java)!!
        val lock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "AskHuman:MqttFrame")
        lock.setReferenceCounted(false)
        lock.acquire(10_000L)
        return AutoCloseable { if (lock.isHeld) lock.release() }
    }

    @SuppressLint("MissingPermission")
    private fun refresh() {
        if (NotificationChannels.canPost(this, NotificationChannels.CONNECTION)) {
            getSystemService(NotificationManager::class.java)!!.notify(ID, statusNotification())
        }
    }

    private fun action(label: String, operation: PendingIntent) =
        Notification.Action.Builder(null, label, operation).build()

    private fun serviceAction(action: String) = PendingIntent.getService(
        this, 0, Intent(this, PersistentMqttService::class.java).setAction(action), PENDING_FLAGS,
    )

    private fun statusNotification(): Notification {
        val state = when {
            (connection as? ConnectionState.Error)?.permanent == true -> "Connection blocked"
            !BackgroundMqttHost.online.value -> "Offline"
            connection is ConnectionState.Connected -> "Connected"
            else -> "Reconnecting"
        }
        val warnings = buildList {
            if (!FlavorCapabilitiesProvider.capabilities.isIgnoringBatteryOptimizations(this@PersistentMqttService)) {
                add("Lock-screen delivery may be delayed")
            }
            if (!NotificationChannels.canPost(this@PersistentMqttService, NotificationChannels.URGENT) ||
                !NotificationChannels.canPost(this@PersistentMqttService, NotificationChannels.QUIET)
            ) add("Request notifications disabled")
        }
        val settings = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
        return Notification.Builder(this, NotificationChannels.CONNECTION)
            .setSmallIcon(R.drawable.ic_mark_chat)
            .setContentTitle(if (warnings.isEmpty()) "AskHuman · $state" else "AskHuman · Degraded · $state")
            .setContentText(warnings.joinToString(" · ").ifEmpty { "Background MQTT" })
            .setContentIntent(PendingIntent.getActivity(this, ID, mainActivityIntent(this), PENDING_FLAGS))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(action("Reconnect", serviceAction(ACTION_RECONNECT)))
            .addAction(action("Stop", serviceAction(ACTION_STOP)))
            .addAction(action("Settings", PendingIntent.getActivity(this, 0, settings, PENDING_FLAGS)))
            .build()
    }

    companion object {
        private const val ID = -2
        private const val ACTION_ENABLE = "askhuman.mqtt.ENABLE"
        private const val ACTION_RECONNECT = "askhuman.mqtt.RECONNECT"
        private const val ACTION_STOP = "askhuman.mqtt.STOP"
        private const val PENDING_FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        internal val persistentModes = setOf(DeliveryMode.BG_MQTT, DeliveryMode.HYBRID)

        fun start(context: Context, enable: Boolean = false, reconnect: Boolean = false) {
            val intent = Intent(context, PersistentMqttService::class.java)
            if (enable) intent.action = ACTION_ENABLE
            if (reconnect) intent.action = ACTION_RECONNECT
            try {
                context.startForegroundService(intent)
            } catch (error: IllegalStateException) {
                if (Build.VERSION.SDK_INT < 31 || error !is ForegroundServiceStartNotAllowedException) throw error
                recordStartBlocked(context, true)
            }
        }

        fun stop(context: Context) {
            val app = context.applicationContext
            CoroutineScope(Dispatchers.IO).launch {
                val engine = BackgroundMqttHost.instance
                if (engine == null) {
                    val store = AndroidStoreFactory.create(app).localStore
                    val prefs = store.preferences
                    if (prefs.deliveryMode in persistentModes) {
                        store.preferences = prefs.copy(deliveryMode = DeliveryMode.FOREGROUND_ONLY)
                    }
                } else {
                    val state = engine.state.value
                    if (state.deliveryMode in persistentModes) {
                        val verified = state.deliveryMode == DeliveryMode.HYBRID && state.macs.isNotEmpty() &&
                            state.macs.values.all { it.pushState?.verified == true }
                        engine.setDeliveryMode(if (verified) DeliveryMode.FCM else DeliveryMode.FOREGROUND_ONLY)
                    }
                }
                app.stopService(Intent(app, PersistentMqttService::class.java))
            }
        }

        fun wasStartBlocked(context: Context): Boolean =
            context.getSharedPreferences("mqtt-service", MODE_PRIVATE).getBoolean("startBlocked", false)

        private fun recordStartBlocked(context: Context, blocked: Boolean) {
            context.getSharedPreferences("mqtt-service", MODE_PRIVATE).edit().putBoolean("startBlocked", blocked).apply()
        }
    }
}
