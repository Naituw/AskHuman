package com.naituw.humaninloop.android.store

import android.content.Context
import com.naituw.humaninloop.store.AtomicJsonLocalStore
import com.naituw.humaninloop.store.LocalStore
import com.naituw.humaninloop.store.Vault
import java.io.File

class AndroidStores internal constructor(val vault: Vault, val localStore: LocalStore)

/** The foreground engine and background notification services share one writer per process. */
object AndroidStoreFactory {
    private var stores: AndroidStores? = null

    /** Only called after the user explicitly opts to replace an unreadable vault. */
    @Synchronized
    fun resetCorruptedVault(context: Context) {
        if (stores == null) {
            resetVault(context)
            File(context.filesDir, "store").deleteRecursively()
            File(context.cacheDir, "attachments").deleteRecursively()
            File(context.cacheDir, "camera").deleteRecursively()
        }
    }

    @Synchronized
    fun create(context: Context): AndroidStores {
        stores?.let { return it }
        val vault = AndroidKeystoreVault(context)
        val local = AtomicJsonLocalStore(File(context.filesDir, "store"))
        return AndroidStores(vault, local).also { stores = it }
    }
}
