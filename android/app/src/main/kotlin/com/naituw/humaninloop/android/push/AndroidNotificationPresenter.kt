package com.naituw.humaninloop.android.push

import android.annotation.SuppressLint
import android.app.ActivityManager
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Bundle
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.android.store.AndroidStores
import com.naituw.humaninloop.android.store.VaultCorruptedException
import com.naituw.humaninloop.android.store.VaultLockedException
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.protocol.PushDeliver
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.PushProbe
import com.naituw.humaninloop.protocol.sha256Hex
import com.naituw.humaninloop.store.DecryptedPush
import com.naituw.humaninloop.store.DecryptedPush.Kind
import com.naituw.humaninloop.store.LocalStore
import com.naituw.humaninloop.store.PendingProbeAck
import com.naituw.humaninloop.store.PushDecryptor
import com.naituw.humaninloop.store.PushDecryptor.Failure
import com.naituw.humaninloop.store.PushResult
import com.naituw.humaninloop.store.Vault
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

enum class NotificationOutcome {
    POSTED, CANCELLED, DUPLICATE_OR_TOMBSTONED, BLOCKED, LOCKED, INVALID;

    val shouldAcknowledge: Boolean
        get() = this == POSTED || this == CANCELLED || this == DUPLICATE_OR_TOMBSTONED
}

enum class ProbeResult { POSTED, REJECTED_NOT_LOCKED, BLOCKED }

/** Inspect without consuming the event. The caller serializes inspection, presentation and commit. */
internal class NotificationIngress(
    vault: Vault,
    private val store: LocalStore,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    private val inspection = object : LocalStore by store {
        override fun recordPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long) =
            store.checkPush(macId, plain, collapseId, nowMs)
    }
    private val decryptor = PushDecryptor(vault, inspection, nowMs)

    fun mqtt(macId: String, delivery: PushDeliver, present: (DecryptedPush) -> NotificationOutcome) =
        finish(decryptor.acceptMqtt(macId, delivery), delivery.collapseId, present)

    fun encrypted(
        ah: ByteArray,
        collapseId: String?,
        source: PushTransportKind,
        onInvalid: () -> Unit,
        present: (DecryptedPush) -> NotificationOutcome,
    ): NotificationOutcome {
        val result = decryptor.decrypt(ah, collapseId)
        val probe = (result as? DecryptedPush)?.kind == Kind.PROBE
        if (probe && source != PushTransportKind.FCM && source != PushTransportKind.UNIFIED_PUSH) {
            return NotificationOutcome.INVALID
        }
        if (!probe && source == PushTransportKind.FCM && !store.preferences.deliveryMode.acceptsFcm) {
            return NotificationOutcome.INVALID
        }
        if (!probe && source == PushTransportKind.UNIFIED_PUSH && !store.preferences.deliveryMode.acceptsUnifiedPush) {
            return NotificationOutcome.INVALID
        }
        when (result) {
            Failure.NOT_AUTHENTIC, Failure.MALFORMED, Failure.UNKNOWN_MAC -> onInvalid()
            else -> Unit
        }
        return finish(result, collapseId, present)
    }

    private fun finish(
        result: PushResult,
        collapseId: String?,
        present: (DecryptedPush) -> NotificationOutcome,
    ): NotificationOutcome = when (result) {
        is DecryptedPush -> {
            val outcome = present(result)
            if (outcome == NotificationOutcome.POSTED || outcome == NotificationOutcome.CANCELLED) {
                store.recordPush(result.macId, result.plain, collapseId, nowMs())
            }
            outcome
        }
        Failure.ALREADY_RESOLVED, Failure.DUPLICATE -> NotificationOutcome.DUPLICATE_OR_TOMBSTONED
        else -> NotificationOutcome.INVALID
    }
}

internal inline fun withNotificationVault(
    onLocked: () -> Unit,
    deliver: () -> NotificationOutcome,
): NotificationOutcome = try {
    deliver()
} catch (_: VaultLockedException) {
    onLocked()
    NotificationOutcome.LOCKED
} catch (_: VaultCorruptedException) {
    NotificationOutcome.INVALID
}

internal data class TrayRequest(val id: Int, val macId: String, val requestId: String)

internal fun reconcileTray(
    store: LocalStore,
    macId: String,
    activeRequestIds: Set<String>,
    tray: Sequence<TrayRequest>,
    cancel: (Int) -> Unit,
) {
    val displayed = mutableSetOf<String>()
    for (entry in tray) {
        if (entry.macId != macId) continue
        if (entry.requestId in activeRequestIds) displayed.add(entry.requestId) else cancel(entry.id)
    }
    for (rid in store.displayedRequestIds(macId)) {
        if (rid !in displayed) store.setDisplayed(macId, rid, false)
    }
}

internal fun mainActivityIntent(context: Context): Intent =
    Intent().setClassName(context, "com.naituw.humaninloop.android.MainActivity")
        .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)

/** Called on an I/O thread. Serialize the store decision and the tray mutation across services. */
class AndroidNotificationPresenter(
    context: Context,
    private val launchIntentFactory: (Context) -> Intent = ::mainActivityIntent,
    private val isForeground: () -> Boolean = {
        BackgroundMqttHost.instance?.state?.value?.foreground ?: run {
            val process = ActivityManager.RunningAppProcessInfo()
            ActivityManager.getMyMemoryState(process)
            process.importance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
        }
    },
) {
    private val app = context.applicationContext
    private val manager = app.getSystemService(NotificationManager::class.java)!!
    private val probes get() = app.getSharedPreferences("push-probes", Context.MODE_PRIVATE)

    init {
        NotificationChannels.create(app)
    }

    fun handleMqttPush(macId: String, delivery: PushDeliver): NotificationOutcome =
        receive { stores ->
            NotificationIngress(stores.vault, stores.localStore).mqtt(macId, delivery) { present(stores, it) }
        }

    fun onNotificationEvent(event: EngineEvent): NotificationOutcome = when (event) {
        is EngineEvent.NotificationReceived -> receive { stores ->
            // PhoneEngine holds trayLock from inspection through the receipt commit.
            present(stores, DecryptedPush(event.macId, event.payload))
        }
        is EngineEvent.NotificationCancelled -> synchronized(trayLock) {
            manager.cancel(notificationId(event.macId, event.requestId))
            NotificationOutcome.CANCELLED
        }
        is EngineEvent.InboxSynced -> {
            reconcileActiveNotifications(event.macId, event.activeRequestIds)
            NotificationOutcome.CANCELLED
        }
        is EngineEvent.MacUnpaired -> {
            val id = event.macId
            if (id != null) cancelAllForMac(id) else cancelAll()
            NotificationOutcome.CANCELLED
        }
        else -> NotificationOutcome.INVALID
    }

    fun handleEncryptedPush(
        ah: ByteArray,
        collapseId: String? = null,
        source: PushTransportKind = PushTransportKind.FCM,
    ): NotificationOutcome = receive { stores ->
        val ingress = NotificationIngress(stores.vault, stores.localStore)
        ingress.encrypted(ah, collapseId, source, onInvalid = {
            fallback(app.getString(R.string.push_check_requests))
        }) { push -> present(stores, push) }
    }

    private fun receive(
        deliver: (AndroidStores) -> NotificationOutcome,
    ): NotificationOutcome = synchronized(trayLock) {
        withNotificationVault(onLocked = { fallback(app.getString(R.string.push_unlock_required)) }) {
            deliver(AndroidStoreFactory.create(app))
        }
    }

    private fun present(stores: AndroidStores, push: DecryptedPush): NotificationOutcome {
        val (macId, plain) = push
        if (push.kind == Kind.PROBE) return handleProbe(stores, push)
        val key = plain.rid ?: return NotificationOutcome.INVALID
        val follow = when (push.kind) {
            Kind.RESOLVED -> {
                manager.cancel(notificationId(macId, key))
                return NotificationOutcome.CANCELLED
            }
            Kind.ASK, Kind.NOTE, Kind.CONFIRM -> false
            Kind.FOLLOW_DONE, Kind.FOLLOW_FAILED, Kind.FOLLOW_INCOMPLETE, Kind.FOLLOW_WAITING -> true
            else -> return NotificationOutcome.INVALID
        }
        val channel = if (push.kind == Kind.NOTE) NotificationChannels.QUIET else NotificationChannels.URGENT
        val extras = Bundle().apply {
            putString(EXTRA_MAC_ID, macId)
            putString(if (follow) EXTRA_AGENT_KEY else EXTRA_REQUEST_ID, key)
            putString(EXTRA_KIND, plain.k)
        }
        val title = listOfNotNull(plain.agent, plain.project, plain.session, plain.mac)
            .filter { it.isNotBlank() }.joinToString(" · ").ifBlank { app.getString(R.string.app_name) }
        val result = post(notificationId(macId, key, follow), channel, title, plain.text, extras)
        if (!follow && result == NotificationOutcome.POSTED) stores.localStore.setDisplayed(macId, key, true)
        return result
    }

    /** Call before sending push.probe. Only the nonce comes back in the authenticated payload. */
    fun expectProbe(macId: String, probe: PushProbe) = synchronized(trayLock) {
        check(probes.edit()
            .putString("nonce.$macId", sha256Hex(probe.probeNonce.encodeToByteArray()))
            .putLong("generation.$macId", probe.regGeneration.toLong())
            .putLong("started.$macId", System.currentTimeMillis())
            .remove("result.$macId")
            .commit())
    }

    fun probeResult(macId: String, regGeneration: ULong?): ProbeResult? {
        val expected = regGeneration?.toLong() ?: return null
        if (probes.getLong("generation.$macId", -1L) != expected) return null
        return probes.getString("result.$macId", null)?.let(ProbeResult::valueOf)
    }

    private fun handleProbe(stores: AndroidStores, push: DecryptedPush): NotificationOutcome {
        val macId = push.macId
        val nonce = requireNotNull(push.probeNonce)
        val now = System.currentTimeMillis()
        val started = probes.getLong("started.$macId", 0)
        if (probes.getString("nonce.$macId", null) != sha256Hex(nonce.encodeToByteArray()) ||
            now - started !in 0L..300_000L
        ) return NotificationOutcome.INVALID

        val locked = app.getSystemService(KeyguardManager::class.java)!!.isDeviceLocked
        if (!canVerifyProbe(isForeground(), locked)) {
            probes.edit().remove("nonce.$macId")
                .putString("result.$macId", ProbeResult.REJECTED_NOT_LOCKED.name).apply()
            return NotificationOutcome.INVALID
        }
        val outcome = post(
            notificationId(macId, "probe"), NotificationChannels.URGENT,
            app.getString(R.string.app_name), app.getString(R.string.push_probe_received),
            Bundle().apply {
                putString(EXTRA_MAC_ID, macId)
                putString(EXTRA_KIND, "probe")
            },
        )
        if (outcome != NotificationOutcome.POSTED) {
            probes.edit().putString("result.$macId", ProbeResult.BLOCKED.name).apply()
            return outcome
        }
        val ack = PendingProbeAck(macId, nonce, probes.getLong("generation.$macId", 0), now, true, started + 60_000)
        stores.vault.savePendingProbeAck(ack)
        probes.edit().remove("nonce.$macId").putString("result.$macId", ProbeResult.POSTED.name).apply()
        BackgroundMqttHost.instance?.let { engine ->
            CoroutineScope(Dispatchers.IO).launch { engine.flushPendingProbeAcks() }
        }
        return outcome
    }

    internal fun postVaultLockedFallback(): NotificationOutcome = synchronized(trayLock) {
        fallback(app.getString(R.string.push_unlock_required))
    }

    private fun fallback(text: String) =
        post(FALLBACK_ID, NotificationChannels.URGENT, app.getString(R.string.app_name), text, Bundle())

    @SuppressLint("MissingPermission")
    private fun post(id: Int, channel: String, title: String, text: String, extras: Bundle): NotificationOutcome {
        if (!NotificationChannels.canPost(app, channel)) return NotificationOutcome.BLOCKED
        val open = PendingIntent.getActivity(
            app, id, launchIntentFactory(app).putExtras(extras),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(app, channel)
            .setSmallIcon(R.drawable.ic_notification_askhuman)
            .setCategory(Notification.CATEGORY_MESSAGE)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .addExtras(extras)
            .setAutoCancel(true)
            .build()
        return try {
            manager.notify(id, notification)
            NotificationOutcome.POSTED
        } catch (_: SecurityException) {
            NotificationOutcome.BLOCKED
        }
    }

    /** Only an authoritative inbox.snapshot for this Mac may trigger tray cleanup. */
    fun reconcileActiveNotifications(macId: String, activeRequestIds: Set<String>) = synchronized(trayLock) {
        val tray = manager.activeNotifications.asSequence().mapNotNull { entry ->
            val extras = entry.notification.extras
            TrayRequest(
                entry.id,
                extras.getString(EXTRA_MAC_ID) ?: return@mapNotNull null,
                extras.getString(EXTRA_REQUEST_ID) ?: return@mapNotNull null,
            )
        }
        reconcileTray(AndroidStoreFactory.create(app).localStore, macId, activeRequestIds, tray, manager::cancel)
    }

    /** Clears all active tray notifications (both request and follow previews) for a removed Mac. */
    fun cancelAllForMac(macId: String) = synchronized(trayLock) {
        for (entry in manager.activeNotifications) {
            if (entry.notification.extras.getString(EXTRA_MAC_ID) == macId) {
                manager.cancel(entry.id)
            }
        }
    }

    /** Clears all active AskHuman tray notifications when forgetting all pairings. */
    fun cancelAll() = synchronized(trayLock) {
        for (entry in manager.activeNotifications) {
            if (entry.notification.extras.containsKey(EXTRA_MAC_ID) || entry.id == FALLBACK_ID) {
                manager.cancel(entry.id)
            }
        }
    }

    companion object {
        const val EXTRA_MAC_ID = "macId"
        const val EXTRA_REQUEST_ID = "requestId"
        const val EXTRA_AGENT_KEY = "agentKey"
        const val EXTRA_KIND = "kind"
        private const val FALLBACK_ID = -1
        internal val trayLock = Any()

        internal fun canVerifyProbe(isForeground: Boolean, isDeviceLocked: Boolean): Boolean =
            !isForeground && isDeviceLocked

        fun notificationId(macId: String, key: String, follow: Boolean = false): Int {
            val domain = if (follow) "follow" else "request"
            val digest = sha256Hex("$domain:$macId:$key".encodeToByteArray())
            return digest.take(8).toLong(16).toInt() and Int.MAX_VALUE
        }
    }
}
