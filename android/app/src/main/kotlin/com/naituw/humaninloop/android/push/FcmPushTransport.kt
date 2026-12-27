package com.naituw.humaninloop.android.push

import android.content.Context
import android.content.pm.PackageManager
import com.google.android.gms.tasks.Tasks
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.protocol.sha256Hex
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.util.concurrent.TimeUnit

class FcmPushTransport(context: Context) : PushTransport {
    override val kind = PushTransportKind.FCM
    private val app = context.applicationContext
    private val stores get() = AndroidStoreFactory.create(app)
    private val preferences get() = app.getSharedPreferences("fcm-registration", Context.MODE_PRIVATE)
    private var pendingTokenRefresh: Boolean
        get() = preferences.getBoolean("pendingTokenRefresh", false)
        set(value) { preferences.edit().putBoolean("pendingTokenRefresh", value).apply() }

    override fun isAvailable(): Boolean {
        val enabled = try {
            app.packageManager.getApplicationInfo("com.google.android.gms", 0).enabled
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }
        return enabled && initializeFirebase(app)
    }

    override suspend fun register() = register(targetMacId = null)

    suspend fun register(targetMacId: String?) = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            check(stores.localStore.preferences.deliveryMode.acceptsFcm) { "FCM delivery is disabled" }
            check(isAvailable()) { "Google Play services or Firebase configuration unavailable" }
            NotificationChannels.create(app)
            check(NotificationChannels.canPost(app, NotificationChannels.URGENT)) { "Notifications are disabled" }
            refreshToken(force = true, targetMacId = targetMacId)
        }
    }

    internal suspend fun onNewToken(token: String) = registrationLock.withLock {
        try {
            if (!stores.localStore.preferences.deliveryMode.acceptsFcm) return@withLock
            saveToken(token)
        } catch (error: Exception) {
            pendingTokenRefresh = true
            throw error
        }
    }

    suspend fun renewIfDue() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            if (!stores.localStore.preferences.deliveryMode.acceptsFcm || !isAvailable()) return@withLock
            val url = stores.vault.broker?.relayUrl.orEmpty()
            if (url.isBlank()) return@withLock
            val previous = stores.vault.pushRegistration(url)
            if (!pendingTokenRefresh && (previous?.provider != "fcm" || previous.env != BuildConfig.PUSH_ENV)) {
                return@withLock
            }
            try {
                refreshToken()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Keep the current route and reconcile the latest SDK token on the next foreground.
                pendingTokenRefresh = true
            }
        }
    }

    private suspend fun refreshToken(force: Boolean = false, targetMacId: String? = null) {
        val messaging = FirebaseMessaging.getInstance()
        saveToken(Tasks.await(messaging.token, 10, TimeUnit.SECONDS), force = force, targetMacId = targetMacId)
        if (!messaging.isAutoInitEnabled) messaging.isAutoInitEnabled = true
    }

    // The gateway creates an unverified generation on every register, even for the same handle.
    private suspend fun saveToken(token: String, force: Boolean = false, targetMacId: String? = null) {
        val vault = stores.vault
        val url = vault.broker?.relayUrl.orEmpty()
        check(url.isNotBlank()) { "No push relay configured" }
        val previous = vault.pushRegistration(url)
        val digest = sha256Hex(token.encodeToByteArray())
        if (force || previous?.matchesFcmToken(BuildConfig.PUSH_ENV, digest, System.currentTimeMillis() / 1000) != true) {
            val registration = PushRelayHttpClient(url).register(token)
            val engine = BackgroundMqttHost.instance
            if (engine == null) {
                // A cold token rotation invalidates the previous generation's probe receipts.
                for (ack in vault.pendingProbeAcks) vault.removePendingProbeAck(ack.macId, ack.probeNonce)
                vault.savePushRegistration(registration)
            } else {
                engine.registerPushHandle(
                    registration.provider, registration.handle, registration.env, registration.expiresAtSec,
                    registration.tokenDigest, registration.relayUrl, force = force, targetMacId = targetMacId,
                )
            }
        }
        if (pendingTokenRefresh) pendingTokenRefresh = false
    }

    override suspend fun health(): PushHealth = withContext(Dispatchers.IO) {
        NotificationChannels.create(app)
        val vault = stores.vault
        val url = vault.broker?.relayUrl.orEmpty()
        val registration = vault.pushRegistration(url)
        val nowSec = System.currentTimeMillis() / 1000
        val registered = registration?.provider == "fcm" && registration.env == BuildConfig.PUSH_ENV &&
            registration.expiresAtSec > nowSec
        val relay = if (url.isBlank()) null else runCatching { PushRelayHttpClient(url).health() }.getOrNull()
        val earliestExpiry = registration?.let { reg ->
            (reg.verifiedExpiryByMac.values + reg.expiresAtSec).minOrNull() ?: reg.expiresAtSec
        } ?: Long.MAX_VALUE
        PushHealth(
            available = isAvailable() && relay?.fcm == true,
            registered = registered,
            urgentEnabled = NotificationChannels.canPost(app, NotificationChannels.URGENT),
            quietEnabled = NotificationChannels.canPost(app, NotificationChannels.QUIET),
            relay = relay,
            expiringSoon = registered && (earliestExpiry - nowSec) <= EXPIRING_SOON_SECS,
        )
    }

    // PhoneEngine owns gateway unregister and vault cleanup. Never re-enter it from this callback.
    override suspend fun disable() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            pendingTokenRefresh = false
            if (!initializeFirebase(app)) return@withLock
            val messaging = FirebaseMessaging.getInstance()
            messaging.isAutoInitEnabled = false
            // Token deletion may fail offline. Auto-init must remain off in that case.
            runCatching { Tasks.await(messaging.deleteToken(), 10, TimeUnit.SECONDS) }
            Unit
        }
    }

    companion object {
        private const val EXPIRING_SOON_SECS = 14L * 24 * 3600
        private val registrationLock = Mutex()

        internal fun initializeFirebase(context: Context): Boolean =
            FirebaseApp.getApps(context).any { it.name == FirebaseApp.DEFAULT_APP_NAME } ||
                FirebaseApp.initializeApp(context) != null
    }
}
