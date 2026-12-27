package com.naituw.humaninloop.android.direct

import android.content.Context
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.platform.FlavorCapabilitiesProvider
import com.naituw.humaninloop.android.push.NotificationChannels
import com.naituw.humaninloop.android.push.PushHealth
import com.naituw.humaninloop.android.push.PushTransport
import com.naituw.humaninloop.android.push.PushTransportKind
import com.naituw.humaninloop.engine.ConnectionState

class BackgroundMqttTransport(context: Context) : PushTransport {
    private val app = context.applicationContext
    private val capabilities = FlavorCapabilitiesProvider.capabilities
    override val kind = PushTransportKind.BG_MQTT

    override fun isAvailable() = capabilities.supportsPersistentMqtt
    override suspend fun register() = capabilities.startPersistentMqtt(app)
    override suspend fun disable() = capabilities.stopPersistentMqtt(app)

    override suspend fun health(): PushHealth {
        NotificationChannels.create(app)
        val state = BackgroundMqttHost.instance?.state?.value
        return PushHealth(
            available = isAvailable() && !PersistentMqttService.wasStartBlocked(app),
            registered = state?.deliveryMode in PersistentMqttService.persistentModes &&
                state?.connection is ConnectionState.Connected,
            urgentEnabled = NotificationChannels.canPost(app, NotificationChannels.URGENT),
            quietEnabled = NotificationChannels.canPost(app, NotificationChannels.QUIET),
            batteryExempt = capabilities.isIgnoringBatteryOptimizations(app),
        )
    }
}
