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
        val action = intent.action
        val isBoot = action == Intent.ACTION_BOOT_COMPLETED
        val isAppUpdate = action == Intent.ACTION_MY_PACKAGE_REPLACED
        if (!isBoot && !isAppUpdate) return
        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val stores = AndroidStoreFactory.create(context)
                val prefs = stores.localStore.preferences
                if ((isAppUpdate || prefs.bootRestoreEnabled) &&
                    prefs.deliveryMode in PersistentMqttService.persistentModes &&
                    stores.vault.pairings.isNotEmpty()
                ) {
                    PersistentMqttService.start(context)
                }
            } catch (_: Exception) {
                // Leave recovery of unavailable storage to the foreground controller.
            } finally {
                pending.finish()
            }
        }
    }
}
