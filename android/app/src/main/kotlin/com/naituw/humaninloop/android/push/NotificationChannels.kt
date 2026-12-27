package com.naituw.humaninloop.android.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.R

object NotificationChannels {
    const val URGENT = "requests_urgent"
    const val QUIET = "requests_quiet"
    const val CONNECTION = "background_connection"

    fun create(context: Context) {
        val channels = buildList {
            val urgent = context.getString(R.string.push_urgent_channel)
            val quiet = context.getString(R.string.push_quiet_channel)
            add(NotificationChannel(URGENT, urgent, NotificationManager.IMPORTANCE_HIGH).apply {
                lockscreenVisibility = Notification.VISIBILITY_PRIVATE
            })
            add(NotificationChannel(QUIET, quiet, NotificationManager.IMPORTANCE_LOW))
            if (BuildConfig.SUPPORTS_PERSISTENT_MQTT) {
                val connection = context.getString(R.string.push_connection_channel)
                add(NotificationChannel(CONNECTION, connection, NotificationManager.IMPORTANCE_LOW))
            }
        }
        context.getSystemService(NotificationManager::class.java)!!.createNotificationChannels(channels)
    }

    fun canPost(context: Context, channel: String): Boolean {
        if (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return false
        val manager = context.getSystemService(NotificationManager::class.java)!!
        return manager.areNotificationsEnabled() &&
            (manager.getNotificationChannel(channel)?.importance ?: NotificationManager.IMPORTANCE_NONE) >
            NotificationManager.IMPORTANCE_NONE
    }
}
