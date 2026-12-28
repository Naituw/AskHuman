package com.naituw.humaninloop.android.platform

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import com.naituw.humaninloop.android.direct.DirectUpdateChecker
import com.naituw.humaninloop.android.direct.PersistentMqttService
import com.naituw.humaninloop.android.direct.RomKeepaliveGuide

object FlavorCapabilitiesProvider {
    val capabilities: FlavorCapabilities = DirectFlavorCapabilities
}

object DirectFlavorCapabilities : FlavorCapabilities {
    override val supportsPersistentMqtt = true
    override val supportsDirectUpdater = true
    override fun startPersistentMqtt(context: Context) = PersistentMqttService.start(context)

    override fun wasPersistentMqttStartBlocked(context: Context) = PersistentMqttService.wasStartBlocked(context)

    override fun stopPersistentMqtt(context: Context) = PersistentMqttService.stop(context)

    override fun reconnectPersistentMqtt(context: Context) = PersistentMqttService.start(context, reconnect = true)

    override fun refreshPersistentMqttStatus(context: Context) = PersistentMqttService.refreshStatus(context)

    override fun requestBatteryOptimizationExemption(context: Context) {
        if (!isIgnoringBatteryOptimizations(context)) {
            val packageUri = Uri.parse("package:${context.packageName}")
            openSettings(context, Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, packageUri))
        }
    }

    override fun romKeepaliveSteps(context: Context) = RomKeepaliveGuide.steps(context)

    override suspend fun checkDirectUpdate(currentVersion: String) = DirectUpdateChecker.check(currentVersion)
    override suspend fun installDirectUpdate(context: Context, update: DirectUpdateInfo) =
        DirectUpdateChecker.downloadAndInstall(context, update)
}
