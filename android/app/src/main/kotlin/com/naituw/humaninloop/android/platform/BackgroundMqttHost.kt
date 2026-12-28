package com.naituw.humaninloop.android.platform

import android.content.Context
import android.os.SystemClock
import androidx.annotation.VisibleForTesting
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.push.FcmPushTransport
import com.naituw.humaninloop.android.push.NotificationOutcome
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.PhoneEngine
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.protocol.DirectOffer
import com.naituw.humaninloop.transport.DirectDialResult
import com.naituw.humaninloop.transport.DirectDialTarget
import com.naituw.humaninloop.transport.DirectDialer
import com.naituw.humaninloop.transport.MqttClient
import com.naituw.humaninloop.transport.MqttConfig
import com.naituw.humaninloop.transport.MqttTraffic
import com.naituw.humaninloop.transport.RealDirectDialer
import com.naituw.humaninloop.transport.RealMqttClient
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import java.io.File

/** Both the UI and the connection service use this process-wide owner, including on a cold boot. */
object BackgroundMqttHost {
    @Volatile
    var instance: RemoteBackend? = null
        private set

    internal val online = MutableStateFlow(true)
    @Volatile internal var acquireForFrame: (() -> AutoCloseable)? = null

    /** Instrumentation-only hook permitting loopback plaintext TCP to local-broker during E2E tests. */
    @VisibleForTesting
    @Volatile
    internal var loopbackPlaintextForTest: Boolean = false

    @Synchronized
    fun get(context: Context, factory: (Context) -> RemoteBackend = ::createEngine): RemoteBackend =
        instance ?: factory(context.applicationContext).also { engine ->
            instance = engine
            NetworkPathMonitor.ensureRegistered(context.applicationContext, engine)
        }

    private fun createEngine(app: Context): RemoteBackend {
        val stores = AndroidStoreFactory.create(app)
        val presenter = AndroidNotificationPresenter(app)
        val baseDirectDialer = RealDirectDialer(
            elapsedRealtimeMs = SystemClock::elapsedRealtime,
            acquireWakeLock = { acquireForFrame?.invoke() },
            canDial = { online.first { it } },
        )
        val directDialer = object : DirectDialer {
            override suspend fun dial(targets: List<DirectDialTarget>, allowLoopback: Boolean): DirectDialResult? =
                baseDirectDialer.dial(targets, allowLoopback = allowLoopback || loopbackPlaintextForTest)

            override suspend fun dialOffer(offer: DirectOffer, allowLoopback: Boolean): DirectDialResult? =
                baseDirectDialer.dialOffer(offer, allowLoopback = allowLoopback || loopbackPlaintextForTest)
        }
        return PhoneEngine(
            stores.vault, stores.localStore,
            mqttFactory = ::mqttClient,
            appVersion = BuildConfig.VERSION_NAME,
            elapsedRealtimeMs = SystemClock::elapsedRealtime,
            directDialer = directDialer,
            directBrowser = AndroidDirectBrowser(app),
            onProbeStarted = presenter::expectProbe,
            onPushDisabled = FcmPushTransport(app)::disable,
            onUnifiedPushDisabled = UnifiedPushTransport(app)::disableLocalOnly,
            notificationLock = AndroidNotificationPresenter.trayLock,
            onNotificationEvent = { event ->
                if (event is EngineEvent.MacUnpaired) {
                    for (dir in listOf("attachments", "camera")) File(app.cacheDir, dir).deleteRecursively()
                }
                deliverNotification(event, presenter::onNotificationEvent)
            },
        )
    }

    internal fun deliverNotification(
        event: EngineEvent,
        present: (EngineEvent) -> NotificationOutcome,
    ): Boolean {
        val lock = if (event is EngineEvent.NotificationReceived) acquireForFrame?.invoke() else null
        return lock.use { present(event).shouldAcknowledge }
    }

    // A connection attempt belongs to PhoneEngine. While offline, suspend it before opening a socket.
    private fun mqttClient(traffic: (MqttTraffic) -> Unit): MqttClient {
        val client = RealMqttClient(
            onTraffic = traffic,
            elapsedRealtimeMs = SystemClock::elapsedRealtime,
            acquireWakeLock = { acquireForFrame?.invoke() },
        )
        return object : MqttClient by client {
            override suspend fun connect(config: MqttConfig) {
                online.first { it }
                val effective = if (loopbackPlaintextForTest) config.copy(insecureLocal = true) else config
                acquireForFrame?.invoke().use { client.connect(effective) }
            }
        }
    }
}
