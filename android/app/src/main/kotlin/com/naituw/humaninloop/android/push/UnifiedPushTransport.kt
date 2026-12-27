package com.naituw.humaninloop.android.push

import android.app.BroadcastOptions
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Binder
import android.os.Build
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.protocol.randomMsgId
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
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

/** Optional RFC 8291 adapter for distributors delivering a wrapped payload. */
fun interface WebPushDecoder {
    fun decryptWebPush(message: ByteArray): ByteArray?
}

/** Endpoints belong to the chosen distributor. Never submit arbitrary URLs to the public relay. */
class UnifiedPushTransport(context: Context) : PushTransport {
    private val app = context.applicationContext
    private val state = app.getSharedPreferences("unified-push", Context.MODE_PRIVATE)
    override val kind = PushTransportKind.UNIFIED_PUSH
    val distributorPackage: String? get() = state.getString("distributor", null)
    val endpoint: String? get() = state.getString("endpoint", null)
    private val token: String? get() = state.getString("token", null)

    fun distributors(): List<String> = app.packageManager.queryBroadcastReceivers(Intent(REGISTER), 0)
        .filter { it.activityInfo.exported }.map { it.activityInfo.packageName }.distinct()

    override fun isAvailable(): Boolean = distributors().let { packages ->
        distributorPackage?.let { it in packages } ?: packages.isNotEmpty()
    }

    suspend fun register(packageName: String) {
        require(packageName in distributors())
        if (distributorPackage != packageName) {
            disable()
            state.edit().putString("distributor", packageName).apply()
        }
        register()
    }

    override suspend fun register() {
        val target = requireNotNull(distributorPackage) { "Select a UnifiedPush distributor first" }
        val registration = token ?: randomMsgId().also { state.edit().putString("token", it).apply() }
        send(target, REGISTER, registration)
    }

    override suspend fun health(): PushHealth {
        NotificationChannels.create(app)
        return PushHealth(
            isAvailable() && !state.getBoolean("unavailable", false), endpoint != null,
            NotificationChannels.canPost(app, NotificationChannels.URGENT),
            NotificationChannels.canPost(app, NotificationChannels.QUIET),
        )
    }

    override suspend fun disable() {
        val target = distributorPackage
        val registration = token
        state.edit().clear().apply()
        if (target != null && registration != null) send(target, UNREGISTER, registration)
    }

    private fun send(target: String, action: String, registration: String, id: String? = null) {
        val intent = Intent(action).setPackage(target).putExtra("token", registration)
        if (id != null) intent.putExtra("id", id)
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
                val url = intent.getStringExtra("endpoint") ?: return
                if (url.toHttpUrlOrNull()?.isHttps != true) return
                state.edit().putString("endpoint", url).remove("unavailable").apply()
            }
            MESSAGE -> {
                val bytes = intent.getByteArrayExtra("bytesMessage") ?: return
                val data = (app as? WebPushDecoder)?.decryptWebPush(bytes) ?: bytes
                handleDecryptedMessage(data)
            }
            TEMP_UNAVAILABLE -> state.edit().putBoolean("unavailable", true).apply()
            UNREGISTERED, REGISTRATION_FAILED -> state.edit().clear().apply()
            else -> return
        }
        intent.getStringExtra("id")?.let { send(target, MESSAGE_ACK, registration, it) }
    }

    /** The outer Web Push layer may be removed. The inner AskHuman envelope is always authenticated. */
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
