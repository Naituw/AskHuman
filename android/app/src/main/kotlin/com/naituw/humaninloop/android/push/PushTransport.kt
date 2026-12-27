package com.naituw.humaninloop.android.push

enum class PushTransportKind { BG_MQTT, FCM, UNIFIED_PUSH }

data class PushHealth(
    val available: Boolean,
    val registered: Boolean,
    val urgentEnabled: Boolean,
    val quietEnabled: Boolean,
    val relay: RelayHealth? = null,
    val batteryExempt: Boolean? = null,
    val expiringSoon: Boolean = false,
)

interface PushTransport {
    val kind: PushTransportKind
    fun isAvailable(): Boolean
    suspend fun register()
    suspend fun health(): PushHealth
    suspend fun disable()
}
