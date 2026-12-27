package com.naituw.humaninloop.android

import android.app.Application
import com.naituw.humaninloop.android.push.NotificationChannels

class AskHumanApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        NotificationChannels.create(this)
    }
}
