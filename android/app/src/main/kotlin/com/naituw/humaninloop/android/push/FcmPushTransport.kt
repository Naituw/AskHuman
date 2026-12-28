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
import com.naituw.humaninloop.store.Vault
import com.naituw.humaninloop.store.normalizeRelayUrl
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

    private fun relayUrls(vault: Vault, targetMacId: String? = null): List<String> {
        val fallback = vault.broker?.relayUrl
        val candidates = if (targetMacId != null) {
            listOfNotNull(vault.pairing(targetMacId)?.effectiveRelayUrl(fallback) ?: fallback)
        } else if (vault.pairings.isNotEmpty()) {
            vault.pairings.values.map { it.effectiveRelayUrl(fallback) }
        } else {
            listOfNotNull(fallback)
        }
        return candidates.mapNotNull { raw ->
            raw.trim().takeIf { it.isNotEmpty() }?.let { runCatching { normalizeRelayUrl(it) }.getOrNull() }
        }.distinct()
    }

    suspend fun renewIfDue() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            if (!stores.localStore.preferences.deliveryMode.acceptsFcm || !isAvailable()) return@withLock
            val urls = relayUrls(stores.vault)
            if (urls.isEmpty()) return@withLock
            val needsRefresh = pendingTokenRefresh || urls.any { url ->
                val previous = stores.vault.pushRegistration(url)
                previous?.provider == "fcm" && previous.env == BuildConfig.PUSH_ENV
            }
            if (!needsRefresh) return@withLock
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
        val urls = relayUrls(vault, targetMacId)
        check(urls.isNotEmpty()) { "No push relay configured" }
        val digest = sha256Hex(token.encodeToByteArray())
        val nowSec = System.currentTimeMillis() / 1000
        for (url in urls) {
            val previous = vault.pushRegistration(url)
            if (force || previous?.matchesFcmToken(BuildConfig.PUSH_ENV, digest, nowSec) != true) {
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
        }
        if (pendingTokenRefresh) pendingTokenRefresh = false
    }

    override suspend fun health(): PushHealth = withContext(Dispatchers.IO) {
        NotificationChannels.create(app)
        val vault = stores.vault
        val urls = relayUrls(vault)
        val nowSec = System.currentTimeMillis() / 1000
        val registrations = urls.mapNotNull { vault.pushRegistration(it) }
        val registered = urls.isNotEmpty() && registrations.size == urls.size && registrations.all { reg ->
            reg.provider == "fcm" && reg.env == BuildConfig.PUSH_ENV && reg.expiresAtSec > nowSec
        }
        val relay = urls.firstOrNull()?.let { url -> runCatching { PushRelayHttpClient(url).health() }.getOrNull() }
        val allRelaysSupportFcm = urls.isNotEmpty() && urls.all { url ->
            runCatching { PushRelayHttpClient(url).health().fcm }.getOrDefault(false)
        }
        val earliestExpiry = registrations.minOfOrNull { reg ->
            (reg.verifiedExpiryByMac.values + reg.expiresAtSec).minOrNull() ?: reg.expiresAtSec
        } ?: Long.MAX_VALUE
        PushHealth(
            available = isAvailable() && allRelaysSupportFcm,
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
