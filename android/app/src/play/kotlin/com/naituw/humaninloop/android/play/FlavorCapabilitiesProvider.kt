package com.naituw.humaninloop.android.platform

import android.content.Context
import android.content.Intent
import android.provider.Settings

object FlavorCapabilitiesProvider {
    val capabilities: FlavorCapabilities = PlayFlavorCapabilities
}

object PlayFlavorCapabilities : FlavorCapabilities {
    override val supportsPersistentMqtt = false
    override val supportsDirectUpdater = false
    override fun startPersistentMqtt(context: Context) = Unit
    override fun stopPersistentMqtt(context: Context) = Unit
    override fun reconnectPersistentMqtt(context: Context) = Unit
    override fun requestBatteryOptimizationExemption(context: Context) =
        openSettings(context, Intent(Settings.ACTION_BATTERY_SAVER_SETTINGS))

    override fun romKeepaliveSteps(context: Context): RomGuideInfo? = null
    override suspend fun checkDirectUpdate(currentVersion: String): DirectUpdateInfo? = null
}
