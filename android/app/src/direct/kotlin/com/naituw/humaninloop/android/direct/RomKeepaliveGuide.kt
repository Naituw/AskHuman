package com.naituw.humaninloop.android.direct

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import com.naituw.humaninloop.android.platform.RomFamily
import com.naituw.humaninloop.android.platform.RomGuideInfo
import com.naituw.humaninloop.android.platform.openSettings

object RomKeepaliveGuide {
    fun steps(context: Context): RomGuideInfo? {
        val rom = listOf(Build.BRAND, Build.DISPLAY, Build.VERSION.INCREMENTAL, Build.FINGERPRINT).joinToString(" ")
        val family = RomFamily.detect(Build.MANUFACTURER, rom) ?: return null
        val chinese = context.resources.configuration.locales[0].language == "zh"
        fun step(zh: String, en: String) = if (chinese) zh else en
        val steps = when (family) {
            RomFamily.HARMONY_NEXT -> return RomGuideInfo(
                family,
                listOf(step(
                    "HarmonyOS NEXT（5 及以上）不支持后台 MQTT。",
                    "Background MQTT is unavailable on HarmonyOS NEXT (5 and later).",
                )),
                supported = false,
            )
            RomFamily.XIAOMI -> listOf(
                step("在应用管理中允许 AskHuman 自启动。", "Allow AskHuman to start automatically in Manage apps."),
                step("将省电策略改为「无限制」，允许后台联网。", "Set Battery saver to No restrictions and allow background data."),
                step("可在最近任务中锁定 AskHuman。", "Optionally lock AskHuman in Recents."),
            )
            RomFamily.HUAWEI -> listOf(
                step("在应用启动管理中关闭 AskHuman 的自动管理。", "In App launch, turn off automatic management for AskHuman."),
                step("允许自启动、关联启动和后台活动。", "Allow auto-launch, secondary launch and running in the background."),
                step("在更多电池设置中开启「休眠时始终保持网络连接」。", "In More battery settings, enable Stay connected while asleep."),
                step("仅支持兼容 Android 的 EMUI 和鸿蒙 4，鸿蒙 NEXT 5+ 除外。", "Only Android-compatible EMUI and HarmonyOS 4 are supported. NEXT 5+ is excluded."),
            )
            RomFamily.COLOR_OS -> listOf(
                step("在应用管理中允许 AskHuman 自启动。", "Allow AskHuman to auto-launch in App management."),
                step("在应用耗电管理中允许后台运行。", "Allow background activity in App battery management."),
                step("关闭睡眠待机优化。", "Turn off Sleep standby optimization."),
            )
            RomFamily.ORIGIN_OS -> listOf(
                step("在权限管理中允许 AskHuman 自启动。", "Allow AskHuman to auto-start in Permissions."),
                step("在后台耗电管理中允许后台高耗电。", "Allow high background power consumption in Battery settings."),
                step("可在最近任务中锁定 AskHuman。", "Optionally lock AskHuman in Recents."),
            )
            RomFamily.MAGIC_OS -> listOf(
                step("在应用启动管理中为 AskHuman 选择手动管理。", "Choose manual management for AskHuman in App launch."),
                step("允许自启动、关联启动和后台活动。", "Allow auto-launch, secondary launch and background activity."),
                step("取消电池限制，开启通知和锁屏提醒。", "Remove battery restrictions and enable notifications on the lock screen."),
            )
        }
        return RomGuideInfo(family, steps + step(
            "将应用退到后台并锁屏，然后从已配对设备发送测试通知，确认手机收到提醒。",
            "Leave the app in the background and lock your phone. Send a test notification from your paired device and check that it arrives.",
        ))
    }

    fun openAppSettings(context: Context) =
        openSettings(context, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")))

    fun openBatterySettings(context: Context) =
        openSettings(context, Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))

    fun openNotificationSettings(context: Context) = openSettings(
        context, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName),
    )
}
