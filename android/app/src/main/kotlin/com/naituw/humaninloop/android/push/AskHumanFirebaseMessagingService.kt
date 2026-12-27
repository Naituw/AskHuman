package com.naituw.humaninloop.android.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import com.naituw.humaninloop.android.store.VaultLockedException
import com.naituw.humaninloop.protocol.Envelope
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.runBlocking
import java.io.IOException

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
        } catch (_: VaultLockedException) {
            // The next explicit registration can retrieve the current token after unlock.
        } catch (_: IOException) {
            // Keep the previous handle until a successful refresh.
        } catch (_: IllegalArgumentException) {
            // Invalid relay URL or response. Do not log the token or response body.
        } catch (_: IllegalStateException) {
            // There is no paired broker yet.
        }
    }
}
