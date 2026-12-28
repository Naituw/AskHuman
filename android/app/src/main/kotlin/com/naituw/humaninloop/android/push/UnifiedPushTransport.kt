package com.naituw.humaninloop.android.push

import android.app.BroadcastOptions
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Binder
import android.os.Build
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.android.store.VaultLockedException
import com.naituw.humaninloop.protocol.WebPushCrypto
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.protocol.randomMsgId
import com.naituw.humaninloop.protocol.sha256Hex
import com.naituw.humaninloop.store.CachedPushRegistration
import com.naituw.humaninloop.store.UNIFIED_PUSH_VAULT_KEY
import com.naituw.humaninloop.store.UnifiedPushKeyPair
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.util.concurrent.Executors

private const val DISTRIBUTOR = "org.unifiedpush.android.distributor."
private const val CONNECTOR = "org.unifiedpush.android.connector."
private const val REGISTER = DISTRIBUTOR + "REGISTER"
private const val UNREGISTER = DISTRIBUTOR + "UNREGISTER"
private const val MESSAGE_ACK = DISTRIBUTOR + "MESSAGE_ACK"
private const val NEW_ENDPOINT = CONNECTOR + "NEW_ENDPOINT"
private const val MESSAGE = CONNECTOR + "MESSAGE"
private const val UNREGISTERED = CONNECTOR + "UNREGISTERED"
private const val REGISTRATION_FAILED = CONNECTOR + "REGISTRATION_FAILED"
private const val TEMP_UNAVAILABLE = CONNECTOR + "TEMP_UNAVAILABLE"

/** Optional RFC 8291 override hook for tests or custom distributor wrappers. */
fun interface WebPushDecoder {
    fun decryptWebPush(message: ByteArray): ByteArray?
}

/**
 * UnifiedPush connector transport.
 *
 * Subscription keys (`p256dh` + `auth` + PKCS#8 private key) live inside the Android Keystore-backed
 * Vault, and paired Macs POST RFC 8291 (`aes128gcm`) encrypted envelopes directly to the distributor's
 * endpoint URL — never through AskHuman's public push relay (D9).
 */
class UnifiedPushTransport(context: Context) : PushTransport {
    private val app = context.applicationContext
    private val state = app.getSharedPreferences("unified-push", Context.MODE_PRIVATE)
    private val stores get() = AndroidStoreFactory.create(app)

    override val kind = PushTransportKind.UNIFIED_PUSH
    val distributorPackage: String? get() = state.getString("distributor", null)
    val endpoint: String? get() = state.getString("endpoint", null)
    val endpointRejected: Boolean get() = state.getBoolean("endpointRejected", false)
    private val token: String? get() = state.getString("token", null)

    fun distributors(): List<String> = app.packageManager.queryBroadcastReceivers(Intent(REGISTER), 0)
        .filter { it.activityInfo.exported }.map { it.activityInfo.packageName }.distinct()

    override fun isAvailable(): Boolean = distributors().let { packages ->
        distributorPackage?.let { it in packages } ?: packages.isNotEmpty()
    }

    suspend fun register(packageName: String) = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            require(packageName in distributors()) { "Selected distributor is not installed" }
            if (distributorPackage != packageName) {
                disableLocalLocked()
                state.edit().putString("distributor", packageName).apply()
            }
            ensureKeyPair()
            requestDistributorEndpointLocked()
        }
    }

    override suspend fun register() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            ensureKeyPair()
            requestDistributorEndpointLocked()
        }
    }

    /**
     * Pushes the already-issued distributor endpoint and stored Web Push keys to paired Macs.
     * Used when re-syncing a single Mac or refreshing an expiring subscription without churning the distributor.
     */
    suspend fun syncToEngine(force: Boolean = false, targetMacId: String? = null) = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            val url = checkNotNull(endpoint) { "UnifiedPush distributor has not provided an endpoint yet" }
            check(WebPushCrypto.isValidUnifiedPushEndpoint(url)) {
                "UnifiedPush endpoint URL is not allowed by security policy"
            }
            val keys = ensureKeyPair()
            submitEndpointToEngineLocked(url, keys, force = force, targetMacId = targetMacId)
        }
    }

    suspend fun renewIfDue() = withContext(Dispatchers.IO) {
        registrationLock.withLock {
            val prefs = runCatching { stores.localStore.preferences }.getOrNull() ?: return@withLock
            if (!prefs.deliveryMode.acceptsUnifiedPush) return@withLock
            val url = endpoint ?: return@withLock
            if (!WebPushCrypto.isValidUnifiedPushEndpoint(url)) return@withLock
            val keys = runCatching { ensureKeyPair() }.getOrNull() ?: return@withLock
            val nowSec = System.currentTimeMillis() / 1000
            val existing = stores.vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY)
            if (existing == null || !existing.matchesUnifiedPush(url, keys.p256dh, keys.auth, nowSec) ||
                existing.expiresAtSec - nowSec <= EXPIRING_SOON_SECS
            ) {
                runCatching { submitEndpointToEngineLocked(url, keys, force = false, targetMacId = null) }
            }
        }
    }

    override suspend fun health(): PushHealth = withContext(Dispatchers.IO) {
        NotificationChannels.create(app)
        val nowSec = System.currentTimeMillis() / 1000
        val reg = runCatching { stores.vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY) }.getOrNull()
        val hasEndpoint = endpoint != null && !endpointRejected
        val earliestExpiry = reg?.let { r ->
            (r.verifiedExpiryByMac.values + r.expiresAtSec).minOrNull() ?: r.expiresAtSec
        } ?: Long.MAX_VALUE
        PushHealth(
            available = isAvailable() && !state.getBoolean("unavailable", false) && !endpointRejected,
            registered = hasEndpoint && reg?.provider == "unifiedpush" && reg.expiresAtSec > nowSec,
            urgentEnabled = NotificationChannels.canPost(app, NotificationChannels.URGENT),
            quietEnabled = NotificationChannels.canPost(app, NotificationChannels.QUIET),
            expiringSoon = hasEndpoint && reg != null && (earliestExpiry - nowSec) <= EXPIRING_SOON_SECS,
        )
    }

    override suspend fun disable() = withContext(Dispatchers.IO) {
        registrationLock.withLock { disableLocalLocked() }
    }

    /** PhoneEngine owns gateway unregister and vault cleanup. Never re-enter it from this callback. */
    internal suspend fun disableLocalOnly() = withContext(Dispatchers.IO) {
        registrationLock.withLock { disableLocalLocked() }
    }

    private fun disableLocalLocked() {
        val target = distributorPackage
        val registration = token
        state.edit().clear().apply()
        runCatching { stores.vault.removePushRegistration(UNIFIED_PUSH_VAULT_KEY) }
        if (target != null && registration != null) send(target, UNREGISTER, registration)
    }

    private fun ensureKeyPair(): UnifiedPushKeyPair {
        val vault = stores.vault
        vault.unifiedPushKeyPair?.let { return it }
        val generated = WebPushCrypto.generateKeys()
        val pair = UnifiedPushKeyPair(generated.privateKeyPkcs8, generated.p256dh, generated.auth)
        vault.saveUnifiedPushKeyPair(pair)
        return pair
    }

    private fun requestDistributorEndpointLocked() {
        val target = requireNotNull(distributorPackage) { "Select a UnifiedPush distributor first" }
        val registration = token ?: randomMsgId().also { state.edit().putString("token", it).apply() }
        state.edit().remove("endpointRejected").remove("unavailable").apply()
        send(target, REGISTER, registration, message = app.getString(R.string.app_name))
    }

    private suspend fun submitEndpointToEngineLocked(
        url: String,
        keys: UnifiedPushKeyPair,
        force: Boolean,
        targetMacId: String?,
    ) {
        val nowSec = System.currentTimeMillis() / 1000
        val expiresAtSec = nowSec + SUBSCRIPTION_TTL_SECS
        val digest = sha256Hex("$url|${keys.p256dh}".encodeToByteArray())
        val engine = BackgroundMqttHost.instance
        if (engine == null) {
            val vault = stores.vault
            val old = vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY)
            if (old?.handle != url || old.p256dh != keys.p256dh || old.auth != keys.auth) {
                for (ack in vault.pendingProbeAcks) vault.removePendingProbeAck(ack.macId, ack.probeNonce)
            }
            vault.savePushRegistration(
                CachedPushRegistration(
                    relayUrl = UNIFIED_PUSH_VAULT_KEY,
                    provider = "unifiedpush",
                    tokenDigest = digest,
                    tokenKind = "unifiedpush_endpoint",
                    env = "direct",
                    handle = url,
                    expiresAtSec = expiresAtSec,
                    p256dh = keys.p256dh,
                    auth = keys.auth,
                ),
            )
        } else {
            engine.registerPushHandle(
                provider = "unifiedpush",
                handle = url,
                env = "direct",
                expiresAtSec = expiresAtSec,
                tokenDigest = digest,
                relayUrl = UNIFIED_PUSH_VAULT_KEY,
                force = force,
                targetMacId = targetMacId,
                p256dh = keys.p256dh,
                auth = keys.auth,
            )
        }
    }

    private fun send(
        target: String,
        action: String,
        registration: String,
        id: String? = null,
        message: String? = null,
    ) {
        val intent = Intent(action).setPackage(target).putExtra("token", registration)
        if (id != null) intent.putExtra("id", id)
        if (message != null) intent.putExtra("message", message)
        if (Build.VERSION.SDK_INT >= 34) {
            val options = BroadcastOptions.makeBasic().setShareIdentityEnabled(true)
            app.sendBroadcast(intent, null, options.toBundle())
        } else {
            val identity = PendingIntent.getBroadcast(
                app, 0, Intent().setPackage("org.unifiedpush.dummy_app"), PendingIntent.FLAG_IMMUTABLE,
            )
            app.sendBroadcast(intent.putExtra("pi", identity))
        }
    }

    internal fun receive(intent: Intent) {
        val registration = token ?: return
        if (intent.getStringExtra("token") != registration) return
        val target = distributorPackage ?: return
        when (intent.action) {
            NEW_ENDPOINT -> {
                val url = intent.getStringExtra("endpoint")?.trim() ?: return
                if (!WebPushCrypto.isValidUnifiedPushEndpoint(url)) {
                    state.edit().remove("endpoint").putBoolean("endpointRejected", true).apply()
                    return
                }
                state.edit().putString("endpoint", url).remove("unavailable").remove("endpointRejected").apply()
                runBlocking {
                    registrationLock.withLock {
                        runCatching {
                            val keys = ensureKeyPair()
                            submitEndpointToEngineLocked(url, keys, force = false, targetMacId = null)
                        }
                    }
                }
            }
            MESSAGE -> {
                val bytes = intent.getByteArrayExtra("bytesMessage")
                    ?: intent.getStringExtra("message")?.encodeToByteArray()
                    ?: return
                val data = decryptIncomingMessage(bytes) ?: return
                handleDecryptedMessage(data)
            }
            TEMP_UNAVAILABLE -> state.edit().putBoolean("unavailable", true).apply()
            UNREGISTERED, REGISTRATION_FAILED -> {
                state.edit().clear().apply()
                runBlocking {
                    registrationLock.withLock {
                        runCatching { stores.vault.removePushRegistration(UNIFIED_PUSH_VAULT_KEY) }
                        val engine = BackgroundMqttHost.instance
                        if (engine != null && engine.state.value.deliveryMode.acceptsUnifiedPush) {
                            runCatching { engine.unregisterPush(null) }
                        }
                    }
                }
            }
            else -> return
        }
        intent.getStringExtra("id")?.let { send(target, MESSAGE_ACK, registration, it) }
    }

    private fun decryptIncomingMessage(bytes: ByteArray): ByteArray? {
        (app as? WebPushDecoder)?.decryptWebPush(bytes)?.let { return it }
        val keys = try {
            stores.vault.unifiedPushKeyPair
        } catch (_: VaultLockedException) {
            AndroidNotificationPresenter(app).postVaultLockedFallback()
            return null
        } catch (_: Exception) {
            return null
        }
        if (keys != null) {
            WebPushCrypto.decryptAes128Gcm(keys.privateKeyPkcs8, keys.p256dh, keys.auth, bytes)?.let { return it }
        }
        // Fallback for unit tests or legacy raw inner-authenticated envelopes; inner AskHuman AEAD still authenticates.
        return bytes.takeIf { it.isNotEmpty() && it[0] == '{'.code.toByte() }
    }

    /** The outer Web Push layer has been removed. The inner AskHuman envelope is always authenticated. */
    fun handleDecryptedMessage(data: ByteArray) {
        val payload = try {
            WireCodec.json.parseToJsonElement(data.decodeToString()) as? JsonObject ?: return
        } catch (_: IllegalArgumentException) {
            return
        }
        val envelope = when (val ah = payload["ah"]) {
            null -> payload.toString()
            is JsonObject -> ah.toString()
            is JsonPrimitive -> ah.content
            else -> return
        }
        val collapse = (payload["collapseId"] as? JsonPrimitive)?.content
        AndroidNotificationPresenter(app).handleEncryptedPush(envelope.encodeToByteArray(), collapse, kind)
    }

    companion object {
        private const val SUBSCRIPTION_TTL_SECS = 365L * 24 * 3600
        private const val EXPIRING_SOON_SECS = 14L * 24 * 3600
        private val registrationLock = Mutex()
    }
}

class UnifiedPushReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val pending = goAsync()
        worker.execute {
            try {
                UnifiedPushTransport(context).receive(intent)
            } finally {
                pending.finish()
            }
        }
    }

    private companion object {
        val worker = Executors.newSingleThreadExecutor()
    }
}

/** The distributor can bind briefly while delivering a message. No persistent work runs here. */
class UnifiedPushBindingService : Service() {
    override fun onBind(intent: Intent) = Binder()
}
