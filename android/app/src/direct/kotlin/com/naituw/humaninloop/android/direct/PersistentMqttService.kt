package com.naituw.humaninloop.android.direct

import android.annotation.SuppressLint
import android.app.AlarmManager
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
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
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
import kotlinx.coroutines.CancellationException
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
    private val alarmManager by lazy { getSystemService(AlarmManager::class.java)!! }
    private var activeNet: Network? = null
    private var started = false
    private var backend: RemoteBackend? = null
    private var connection: ConnectionState = ConnectionState.Connecting
    private var foreground = false
    private var anyDirectOnline = false

    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            val prev = activeNet
            val switching = prev != null && prev != network
            activeNet = network
            BackgroundMqttHost.online.value = true
            // Switch sockets on network handover, or cancel exponential backoff immediately when returning online.
            when {
                switching -> reconnect(clean = false)
                connection !is ConnectionState.Connected && connection !is ConnectionState.Connecting -> reconnect(clean = false)
                else -> refresh()
            }
        }

        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            if (network != activeNet) return
            if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) {
                BackgroundMqttHost.online.value = true
                val err = connection as? ConnectionState.Error
                if (err != null && !err.permanent) {
                    reconnect(clean = false)
                }
            }
        }

        override fun onLost(network: Network) {
            if (network != activeNet) return
            val fallback = connectivity.activeNetwork?.takeIf { it != network }
            if (fallback != null) {
                activeNet = fallback
                BackgroundMqttHost.online.value = true
                reconnect(clean = false)
            } else {
                activeNet = null
                BackgroundMqttHost.online.value = false
                // Drop the dead socket immediately without blocking on clean DISCONNECT timeouts.
                reconnect(clean = false)
            }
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
            synchronized(lifecycleLock) {
                startPending = false
                running = false
                stopRequested = false
            }
            recordStartBlocked(this, true)
            stopSelf()
            return START_NOT_STICKY
        }
        recordStartBlocked(this, false)
        val shouldStopImmediately = synchronized(lifecycleLock) {
            startPending = false
            running = true
            val pendingStop = stopRequested
            stopRequested = false
            pendingStop
        }
        if (shouldStopImmediately) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_STOP) {
            stop(this)
            return START_NOT_STICKY
        }
        if (!started) {
            started = true
            activeNet = connectivity.activeNetwork
            BackgroundMqttHost.online.value = activeNet != null
            BackgroundMqttHost.acquireForFrame = { acquireForFrame() }
            connectivity.registerDefaultNetworkCallback(networks, Handler(mainLooper))
            scope.launch {
                val engine = try {
                    withContext(Dispatchers.IO) {
                        BackgroundMqttHost.get(applicationContext).also { it.start() }
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    stopSelf()
                    return@launch
                }
                if (engine.state.value.macs.isEmpty()) {
                    stopSelf()
                    return@launch
                }
                backend = engine
                if (intent?.action == ACTION_RECONNECT) reconnect(manual = true)
                engine.state.map {
                    listOf(
                        it.connection,
                        it.foreground,
                        it.deliveryMode in persistentModes && it.macs.isNotEmpty(),
                        it.macs.values.any { mac -> mac.isDirect && mac.online },
                    )
                }.distinctUntilChanged().collect { snapshot ->
                    val state = snapshot[0] as ConnectionState
                    val fg = snapshot[1] as Boolean
                    val shouldRun = snapshot[2] as Boolean
                    val directOnline = snapshot[3] as Boolean
                    if (!shouldRun) {
                        stopSelf()
                    } else {
                        connection = state
                        foreground = fg
                        anyDirectOnline = directOnline
                        updateKeepaliveAlarm()
                        refresh()
                    }
                }
            }
        } else when (intent?.action) {
            ACTION_RECONNECT -> reconnect(manual = true)
            ACTION_REFRESH_STATUS -> refresh()
            ACTION_KEEPALIVE_PING -> handleKeepalivePing()
        }
        return START_STICKY
    }

    private fun reconnect(manual: Boolean = false, clean: Boolean = true) {
        if (!manual && (connection as? ConnectionState.Error)?.permanent == true) return
        cancelKeepaliveAlarm()
        connection = ConnectionState.Connecting
        refresh()
        val engine = backend ?: return
        scope.launch {
            if (clean) engine.reconnect() else engine.reconnectUngracefully()
        }
    }

    private fun handleKeepalivePing() {
        val engine = backend ?: return
        if (foreground || (connection !is ConnectionState.Connected && !anyDirectOnline)) return
        scope.launch {
            val alive = withContext(Dispatchers.IO) {
                acquireForFrame(15_000L).use {
                    engine.probeConnection(timeoutMs = 8_000L, minIdleMs = 20_000L)
                }
            }
            if (alive) updateKeepaliveAlarm()
        }
    }

    private fun keepalivePendingIntent(): PendingIntent = PendingIntent.getForegroundService(
        this,
        REQ_KEEPALIVE,
        Intent(this, PersistentMqttService::class.java).setAction(ACTION_KEEPALIVE_PING),
        PENDING_FLAGS,
    )

    private fun updateKeepaliveAlarm() {
        if (started && !foreground && (connection is ConnectionState.Connected || anyDirectOnline)) {
            val keepAliveSecs = runCatching {
                AndroidStoreFactory.create(applicationContext).localStore.preferences.bgKeepAliveSecs
            }.getOrDefault(60)
            // Wake at 70% of keepalive so even with Android's 75% inexact alarm window (1.225x max)
            // the probe still lands comfortably before the broker's 1.5x keepalive timeout.
            val intervalMs = (keepAliveSecs * 700L).coerceAtLeast(30_000L)
            val triggerAt = SystemClock.elapsedRealtime() + intervalMs
            alarmManager.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, triggerAt, keepalivePendingIntent())
        } else {
            cancelKeepaliveAlarm()
        }
    }

    private fun cancelKeepaliveAlarm() {
        alarmManager.cancel(keepalivePendingIntent())
    }

    override fun onDestroy() {
        cancelKeepaliveAlarm()
        synchronized(lifecycleLock) {
            running = false
            startPending = false
            stopRequested = false
        }
        scope.cancel()
        if (started) {
            connectivity.unregisterNetworkCallback(networks)
            BackgroundMqttHost.acquireForFrame = null
            BackgroundMqttHost.online.value = true
        }
        super.onDestroy()
    }

    private fun acquireForFrame(timeoutMs: Long = 10_000L): AutoCloseable {
        val power = getSystemService(PowerManager::class.java)!!
        val lock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "AskHuman:MqttFrame")
        lock.setReferenceCounted(false)
        lock.acquire(timeoutMs)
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

    private fun serviceAction(action: String, requestCode: Int) = PendingIntent.getService(
        this, requestCode, Intent(this, PersistentMqttService::class.java).setAction(action), PENDING_FLAGS,
    )

    private fun statusNotification(): Notification {
        val state = when {
            (connection as? ConnectionState.Error)?.permanent == true -> getString(R.string.status_connection_blocked)
            !BackgroundMqttHost.online.value -> getString(R.string.status_offline)
            connection is ConnectionState.Connected -> getString(R.string.status_connected)
            else -> getString(R.string.status_reconnecting)
        }
        val warnings = buildList {
            if (!FlavorCapabilitiesProvider.capabilities.isIgnoringBatteryOptimizations(this@PersistentMqttService)) {
                add(getString(R.string.fgs_warn_battery))
            }
            if (!NotificationChannels.canPost(this@PersistentMqttService, NotificationChannels.URGENT) ||
                !NotificationChannels.canPost(this@PersistentMqttService, NotificationChannels.QUIET)
            ) add(getString(R.string.fgs_warn_notifications))
        }
        val title = if (warnings.isEmpty()) R.string.fgs_title_normal else R.string.fgs_title_degraded
        val settings = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
        return Notification.Builder(this, NotificationChannels.CONNECTION)
            .setSmallIcon(R.drawable.ic_notification_askhuman)
            .setContentTitle(getString(title, state))
            .setContentText(warnings.joinToString(" · ").ifEmpty { getString(R.string.fgs_text_default) })
            .setContentIntent(PendingIntent.getActivity(this, ID, mainActivityIntent(this), PENDING_FLAGS))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(action(getString(R.string.action_reconnect), serviceAction(ACTION_RECONNECT, REQ_RECONNECT)))
            .addAction(action(getString(R.string.action_stop), serviceAction(ACTION_STOP, REQ_STOP)))
            .addAction(action(getString(R.string.action_settings), PendingIntent.getActivity(this, REQ_SETTINGS, settings, PENDING_FLAGS)))
            .build()
    }

    companion object {
        private const val ID = -2
        private const val REQ_RECONNECT = 1
        private const val REQ_STOP = 2
        private const val REQ_SETTINGS = 3
        private const val REQ_KEEPALIVE = 4
        private const val ACTION_RECONNECT = "askhuman.mqtt.RECONNECT"
        private const val ACTION_STOP = "askhuman.mqtt.STOP"
        private const val ACTION_REFRESH_STATUS = "askhuman.mqtt.REFRESH_STATUS"
        private const val ACTION_KEEPALIVE_PING = "askhuman.mqtt.KEEPALIVE_PING"
        private const val PENDING_FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        internal val persistentModes = setOf(DeliveryMode.BG_MQTT, DeliveryMode.HYBRID)

        private val lifecycleLock = Any()
        private var startPending = false
        private var stopRequested = false
        private var running = false

        fun refreshStatus(context: Context) {
            val active = synchronized(lifecycleLock) { running }
            if (!active) return
            val intent = Intent(context, PersistentMqttService::class.java).setAction(ACTION_REFRESH_STATUS)
            runCatching { context.startService(intent) }
        }

        fun start(context: Context, reconnect: Boolean = false) {
            if (BackgroundMqttHost.instance?.state?.value?.macs?.isEmpty() == true) {
                return
            }
            val intent = Intent(context, PersistentMqttService::class.java)
            if (reconnect) intent.action = ACTION_RECONNECT
            synchronized(lifecycleLock) {
                startPending = true
                stopRequested = false
            }
            try {
                context.startForegroundService(intent)
            } catch (error: IllegalStateException) {
                synchronized(lifecycleLock) {
                    startPending = false
                    stopRequested = false
                }
                if (Build.VERSION.SDK_INT < 31 || error !is ForegroundServiceStartNotAllowedException) throw error
                recordStartBlocked(context, true)
            }
        }

        fun stop(context: Context) {
            val app = context.applicationContext
            CoroutineScope(Dispatchers.IO).launch {
                try {
                    val engine = BackgroundMqttHost.get(app)
                    engine.start()
                    val state = engine.state.value
                    if (state.deliveryMode in persistentModes) {
                        val verified = state.deliveryMode == DeliveryMode.HYBRID && state.macs.isNotEmpty() &&
                            state.macs.values.all { it.pushState?.verified == true }
                        engine.setDeliveryMode(if (verified) DeliveryMode.FCM else DeliveryMode.FOREGROUND_ONLY)
                    }
                } catch (_: Exception) {
                    // Even a cold notification action with unavailable storage must stop the service.
                } finally {
                    val shouldStopService = synchronized(lifecycleLock) {
                        if (startPending) {
                            stopRequested = true
                            false
                        } else {
                            running
                        }
                    }
                    if (shouldStopService) {
                        app.stopService(Intent(app, PersistentMqttService::class.java))
                    }
                }
            }
        }

        fun wasStartBlocked(context: Context): Boolean =
            context.getSharedPreferences("mqtt-service", MODE_PRIVATE).getBoolean("startBlocked", false)

        private fun recordStartBlocked(context: Context, blocked: Boolean) {
            context.getSharedPreferences("mqtt-service", MODE_PRIVATE).edit().putBoolean("startBlocked", blocked).apply()
        }
    }
}
