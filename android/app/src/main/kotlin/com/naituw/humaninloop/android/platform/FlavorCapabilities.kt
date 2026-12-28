package com.naituw.humaninloop.android.platform

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.Settings

interface FlavorCapabilities {
    val supportsPersistentMqtt: Boolean
    val supportsDirectUpdater: Boolean
    fun startPersistentMqtt(context: Context)
    fun stopPersistentMqtt(context: Context)
    fun reconnectPersistentMqtt(context: Context)
    fun refreshPersistentMqttStatus(context: Context) = Unit
    fun wasPersistentMqttStartBlocked(context: Context): Boolean = false
    fun isIgnoringBatteryOptimizations(context: Context): Boolean =
        context.getSystemService(PowerManager::class.java)!!.isIgnoringBatteryOptimizations(context.packageName)

    fun requestBatteryOptimizationExemption(context: Context)
    fun romKeepaliveSteps(context: Context): RomGuideInfo?
    suspend fun checkDirectUpdate(currentVersion: String): DirectUpdateInfo?
    suspend fun installDirectUpdate(context: Context, update: DirectUpdateInfo) = Unit
}

data class DirectUpdateInfo(
    val version: String,
    val apkUrl: String,
    val sha256: String?,
)

data class RomGuideInfo(
    val family: RomFamily,
    val steps: List<String>,
    val supported: Boolean = true,
)

enum class RomFamily {
    XIAOMI, HUAWEI, HARMONY_NEXT, COLOR_OS, ORIGIN_OS, MAGIC_OS;

    companion object {
        fun detect(manufacturer: String, rom: String): RomFamily? {
            val name = manufacturer.lowercase()
            val build = rom.lowercase()
            val harmony = Regex("""harmony\s*os[ _-]*(next|\d+)""").find(build)?.groupValues?.get(1)
            return when {
                harmony == "next" || (harmony?.toIntOrNull() ?: 0) >= 5 -> HARMONY_NEXT
                name == "honor" || "magicos" in build || "magic ui" in build -> MAGIC_OS
                name in setOf("xiaomi", "redmi", "poco") || "miui" in build || "hyperos" in build -> XIAOMI
                name == "huawei" || "emui" in build || harmony != null -> HUAWEI
                name in setOf("oppo", "realme", "oneplus") || "coloros" in build -> COLOR_OS
                name in setOf("vivo", "iqoo") || "originos" in build -> ORIGIN_OS
                else -> null
            }
        }
    }
}

internal fun openSettings(context: Context, settings: Intent) {
    try {
        context.startActivity(settings.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: ActivityNotFoundException) {
        val details = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}"))
        context.startActivity(details.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
