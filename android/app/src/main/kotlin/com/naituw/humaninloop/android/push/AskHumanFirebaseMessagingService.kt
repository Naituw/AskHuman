package com.naituw.humaninloop.android.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import com.naituw.humaninloop.protocol.Envelope
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.runBlocking

/** Transport hints are unauthenticated. Only the inner PushPlain determines the action and preview. */
class EncryptedPush(
    val ah: ByteArray,
    val kind: String?,
    val collapseId: String?,
    val locKey: String?,
) {
    companion object {
        fun fromFcm(data: Map<String, String>): EncryptedPush? {
            val envelope = Envelope(
                f = data["ah_f"] ?: return null,
                k = data["ah_k"]?.toIntOrNull() ?: return null,
                n = data["ah_n"] ?: return null,
                c = data["ah_c"] ?: return null,
            )
            return EncryptedPush(
                WireCodec.json.encodeToString(envelope).encodeToByteArray(),
                data["kind"], data["collapseId"], data["locKey"],
            )
        }
    }
}

internal val DeliveryMode.acceptsFcm: Boolean
    get() = this == DeliveryMode.FCM || this == DeliveryMode.HYBRID

internal val DeliveryMode.acceptsUnifiedPush: Boolean
    get() = this == DeliveryMode.UNIFIED_PUSH

class AskHumanFirebaseMessagingService : FirebaseMessagingService() {
    override fun onCreate() {
        super.onCreate()
        FcmPushTransport.initializeFirebase(this)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val push = EncryptedPush.fromFcm(message.data) ?: return
        // The presenter checks the current delivery mode against the authenticated kind.
        AndroidNotificationPresenter(this).handleEncryptedPush(push.ah, push.collapseId, PushTransportKind.FCM)
    }

    override fun onNewToken(token: String) {
        try {
            val transport = FcmPushTransport(this)
            runBlocking { transport.onNewToken(token) }
        } catch (_: Exception) {
            // The transport persisted pendingTokenRefresh. Never log the token or relay response.
        }
    }
}
