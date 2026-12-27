package com.naituw.humaninloop.android.direct

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

class BootRestoreReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val prefs = AndroidStoreFactory.create(context).localStore.preferences
                if (prefs.bootRestoreEnabled && prefs.deliveryMode in PersistentMqttService.persistentModes) {
                    PersistentMqttService.start(context)
                }
            } finally {
                pending.finish()
            }
        }
    }
}
