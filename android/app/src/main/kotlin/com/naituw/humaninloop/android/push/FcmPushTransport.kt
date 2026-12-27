package com.naituw.humaninloop.android.push

import android.content.Context
import android.content.pm.PackageManager
import com.google.android.gms.tasks.Tasks
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.protocol.HANDLE_REFRESH_DAYS
import com.naituw.humaninloop.protocol.sha256Hex
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.util.concurrent.TimeUnit

class FcmPushTransport(context: Context) : PushTransport {
    override val kind = PushTransportKind.FCM
    private val app = context.applicationContext
    private val stores get() = AndroidStoreFactory.create(app)

    override fun isAvailable(): Boolean {
        val enabled = try {
            app.packageManager.getApplicationInfo("com.google.android.gms", 0).enabled
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }
        return enabled && initializeFirebase(app)
    }

    override suspend fun register() = withContext(Dispatchers.IO) {
        check(isAvailable()) { "Google Play services or Firebase configuration unavailable" }
        NotificationChannels.create(app)
        check(NotificationChannels.canPost(app, NotificationChannels.URGENT)) { "Notifications are disabled" }
        val messaging = FirebaseMessaging.getInstance()
        val token = Tasks.await(messaging.token, 10, TimeUnit.SECONDS)
        saveToken(token)
        messaging.isAutoInitEnabled = true
    }

    internal suspend fun onNewToken(token: String) {
        if (stores.localStore.preferences.deliveryMode.acceptsFcm) {
            saveToken(token)
        }
    }

    /** Proactively renews a cached FCM handle within 30 days of expiry during normal foreground usage. */
    suspend fun renewIfDue() = withContext(Dispatchers.IO) {
        if (!stores.localStore.preferences.deliveryMode.acceptsFcm || !isAvailable()) return@withContext
        val url = stores.vault.broker?.relayUrl.orEmpty()
        if (url.isBlank()) return@withContext
        val previous = stores.vault.pushRegistration(url) ?: return@withContext
        if (previous.provider != "fcm" || previous.env != BuildConfig.PUSH_ENV) return@withContext
        val renewCutoff = System.currentTimeMillis() / 1000 + HANDLE_REFRESH_DAYS * 86_400L
        if (previous.expiresAtSec <= renewCutoff) {
            runCatching { register() }
        }
    }

    // Token acquisition can itself trigger onNewToken. Never rotate a current, verified handle twice.
    private suspend fun saveToken(token: String) = registrationLock.withLock {
        val vault = stores.vault
        val url = vault.broker?.relayUrl.orEmpty()
        check(url.isNotBlank()) { "No push relay configured" }
        val previous = vault.pushRegistration(url)
        if (previous?.provider == "fcm" && previous.env == BuildConfig.PUSH_ENV &&
            previous.tokenDigest == sha256Hex(token.encodeToByteArray()) &&
            previous.expiresAtSec > System.currentTimeMillis() / 1000 + HANDLE_REFRESH_DAYS * 86_400L
        ) return@withLock
        val registration = PushRelayHttpClient(url).register(token)
        val engine = BackgroundMqttHost.instance
        if (engine == null) {
            vault.savePushRegistration(registration)
        } else {
            engine.registerPushHandle(
                registration.provider, registration.handle, registration.env, registration.expiresAtSec,
                registration.tokenDigest, registration.relayUrl,
            )
        }
    }

    override suspend fun health(): PushHealth = withContext(Dispatchers.IO) {
        NotificationChannels.create(app)
        val vault = stores.vault
        val url = vault.broker?.relayUrl.orEmpty()
        val registration = vault.pushRegistration(url)
        val relay = if (url.isBlank()) null else runCatching { PushRelayHttpClient(url).health() }.getOrNull()
        PushHealth(
            available = isAvailable() && relay?.fcm == true,
            registered = registration?.provider == "fcm" && registration.env == BuildConfig.PUSH_ENV &&
                registration.expiresAtSec > System.currentTimeMillis() / 1000,
            urgentEnabled = NotificationChannels.canPost(app, NotificationChannels.URGENT),
            quietEnabled = NotificationChannels.canPost(app, NotificationChannels.QUIET),
            relay = relay,
        )
    }

    override suspend fun disable() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            val engine = BackgroundMqttHost.instance
            if (engine != null) {
                engine.unregisterPush()
            } else {
                val vault = stores.vault
                vault.broker?.relayUrl?.let { vault.removePushRegistration(it) }
            }
        }
        if (isAvailable()) {
            val messaging = FirebaseMessaging.getInstance()
            messaging.isAutoInitEnabled = false
            Tasks.await(messaging.deleteToken(), 10, TimeUnit.SECONDS)
        }
    }

    companion object {
        private val registrationLock = Mutex()

        internal fun initializeFirebase(context: Context): Boolean =
            FirebaseApp.getApps(context).any { it.name == FirebaseApp.DEFAULT_APP_NAME } ||
                FirebaseApp.initializeApp(context) != null
    }
}
