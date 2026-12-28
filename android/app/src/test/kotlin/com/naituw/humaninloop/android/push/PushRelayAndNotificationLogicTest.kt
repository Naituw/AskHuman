package com.naituw.humaninloop.android.push

import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.platform.RomFamily
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter.Companion.canVerifyProbe
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter.Companion.notificationId
import com.naituw.humaninloop.android.store.VaultLockedException
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.PhoneEngine
import com.naituw.humaninloop.protocol.KEY_BYTES
import com.naituw.humaninloop.protocol.KID_PAIR
import com.naituw.humaninloop.protocol.PushDeliver
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.protocol.randomDeviceId
import com.naituw.humaninloop.protocol.randomEventId
import com.naituw.humaninloop.protocol.sealPush
import com.naituw.humaninloop.store.DecryptedPush
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.InMemoryLocalStore
import com.naituw.humaninloop.store.InMemoryVault
import com.naituw.humaninloop.store.PairedMacSecret
import com.naituw.humaninloop.store.PushDecryptor
import com.naituw.humaninloop.store.PushDecryptor.Failure
import com.naituw.humaninloop.store.PushDisposition
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class PushRelayAndNotificationLogicTest {
    private var now = 1_800_000_000_000L
    private val mac = randomDeviceId()
    private val key = ByteArray(KEY_BYTES) { it.toByte() }
    private val vault = InMemoryVault().apply {
        savePairing(PairedMacSecret(mac, "Desktop", m2p = key, p2m = ByteArray(KEY_BYTES), pairedAtMs = now))
    }
    private val store = InMemoryLocalStore { now }
    private val decryptor = PushDecryptor(vault, store) { now }
    private val ingress = NotificationIngress(vault, store) { now }
    private val ask = PushPlain("ask", "Desktop", "Agent", "SampleApp", "Continue?", now, randomEventId(), "a")
    private fun mqtt(plain: PushPlain) =
        decryptor.acceptMqtt(mac, PushDeliver(requireNotNull(plain.eid), "alert", "rq-a", plain))

    private fun data(plain: PushPlain): Map<String, String> {
        val sealed = sealPush(key, mac, KID_PAIR, plain)
        val ah = WireCodec.json.parseToJsonElement(sealed.decodeToString()).jsonObject
        return listOf("f", "k", "n", "c").associate { "ah_$it" to ah.getValue(it).jsonPrimitive.content } +
            mapOf("collapseId" to "rq-a", "kind" to "alert", "locKey" to "PUSH_ASK")
    }

    private fun fcm(plain: PushPlain) = requireNotNull(EncryptedPush.fromFcm(data(plain))).let {
        decryptor.decrypt(it.ah, it.collapseId)
    }

    @Test
    fun identifiersAreStableAcrossProcessesAndScopedByMacAndType() {
        assertEquals(1_845_408_148, notificationId("mac-1", "req-1"))
        assertNotEquals(notificationId("mac-2", "req-1"), notificationId("mac-1", "req-1"))
        assertNotEquals(notificationId("mac-1", "req-2"), notificationId("mac-1", "req-1"))
        assertNotEquals(notificationId("mac-1", "req-1", follow = true), notificationId("mac-1", "req-1"))
    }

    @Test
    fun stringDataBecomesAnAuthenticatedEnvelopeAndOuterHintsCannotResolveARequest() {
        val fields = data(ask)
        val push = requireNotNull(EncryptedPush.fromFcm(fields + ("kind" to "replace")))
        assertEquals("replace", push.kind)
        assertEquals("rq-a", push.collapseId)
        assertEquals("PUSH_ASK", push.locKey)
        assertEquals(DecryptedPush(mac, ask), decryptor.decrypt(push.ah, push.collapseId))
        for (field in listOf("ah_f", "ah_k", "ah_n", "ah_c")) {
            assertNull(EncryptedPush.fromFcm(fields - field))
        }
        assertNull(EncryptedPush.fromFcm(fields + ("ah_k" to "invalid")))
    }

    @Test
    fun mqttAndFcmUseTheSameEventIdInEitherOrder() {
        assertEquals(DecryptedPush(mac, ask), mqtt(ask))
        assertEquals(Failure.DUPLICATE, fcm(ask.copy(ts = now + 1)))
        val next = ask.copy(eid = randomEventId())
        assertEquals(DecryptedPush(mac, next), fcm(next))
        assertEquals(Failure.DUPLICATE, mqtt(next))
    }

    @Test
    fun resolvedBeforeAlertSuppressesLateDeliveryForExactlyOneDay() {
        store.setDisplayed(mac, "a", true)
        val withdrawal = ask.copy(k = "resolved", eid = randomEventId())
        assertEquals(DecryptedPush(mac, withdrawal), mqtt(withdrawal))
        assertTrue(store.displayedRequestIds(mac).isEmpty())
        assertEquals(Failure.ALREADY_RESOLVED, fcm(ask))
        now += 86_400_000L - 1
        assertTrue(store.isResolved(mac, "a"))
        assertEquals(Failure.ALREADY_RESOLVED, mqtt(ask.copy(ts = now, eid = randomEventId())))
        now++
        assertFalse(store.isResolved(mac, "a"))
        val fresh = ask.copy(ts = now, eid = randomEventId())
        assertEquals(DecryptedPush(mac, fresh), fcm(fresh))
    }

    @Test
    fun legacyEventsRemainScopedAndStaleDataCannotConsumeAnEventId() {
        assertEquals(Failure.STALE, fcm(ask.copy(ts = now - 3_600_001)))
        assertEquals(Failure.STALE, mqtt(ask.copy(ts = now + 300_001)))
        assertEquals(DecryptedPush(mac, ask), fcm(ask))
        val legacy = ask.copy(eid = null)
        assertEquals(DecryptedPush(mac, legacy), fcm(legacy))
        assertEquals(Failure.DUPLICATE, fcm(legacy))
        val confirm = legacy.copy(k = "confirm")
        assertEquals(DecryptedPush(mac, confirm), fcm(confirm))
    }

    @Test
    fun probeNeedsBothBackgroundAndDeviceLockAndCannotArriveOverMqtt() {
        assertFalse(canVerifyProbe(isForeground = true, isDeviceLocked = true))
        assertFalse(canVerifyProbe(isForeground = false, isDeviceLocked = false))
        assertFalse(canVerifyProbe(isForeground = true, isDeviceLocked = false))
        assertTrue(canVerifyProbe(isForeground = false, isDeviceLocked = true))
        val probe = ask.copy(k = "probe", rid = null, text = "nonce")
        assertEquals(Failure.MALFORMED, mqtt(probe))
        assertEquals("nonce", (fcm(probe) as DecryptedPush).probeNonce)
    }

    @Test
    fun onlyTerminalNotificationOutcomesAcknowledgeMqtt() {
        assertEquals(
            setOf(NotificationOutcome.POSTED, NotificationOutcome.CANCELLED, NotificationOutcome.DUPLICATE_OR_TOMBSTONED),
            NotificationOutcome.entries.filter { it.shouldAcknowledge }.toSet(),
        )
    }

    @Test
    fun blockedAndLockedDeliveriesRemainEligibleAcrossTransports() {
        store.preferences = store.preferences.copy(deliveryMode = DeliveryMode.HYBRID)
        val delivery = PushDeliver(requireNotNull(ask.eid), "alert", "rq-a", ask)
        val push = requireNotNull(EncryptedPush.fromFcm(data(ask)))
        val blocked = ingress.mqtt(mac, delivery) { NotificationOutcome.BLOCKED }
        assertEquals(NotificationOutcome.BLOCKED, blocked)
        assertFalse(blocked.shouldAcknowledge)
        var showedFallback = false
        val locked = withNotificationVault(onLocked = { showedFallback = true }) {
            ingress.encrypted(push.ah, push.collapseId, PushTransportKind.FCM, { error("Invalid") }) {
                throw VaultLockedException()
            }
        }
        assertTrue(showedFallback)
        assertEquals(NotificationOutcome.LOCKED, locked)
        assertFalse(locked.shouldAcknowledge)
        val denied = ingress.encrypted(push.ah, push.collapseId, PushTransportKind.FCM, { error("Invalid") }) {
            NotificationOutcome.BLOCKED
        }
        assertEquals(NotificationOutcome.BLOCKED, denied)
        val posted = ingress.mqtt(mac, delivery) { NotificationOutcome.POSTED }
        assertEquals(NotificationOutcome.POSTED, posted)
        val duplicate = ingress.encrypted(push.ah, push.collapseId, PushTransportKind.FCM, { error("Invalid") }) {
            error("Already displayed")
        }
        assertEquals(NotificationOutcome.DUPLICATE_OR_TOMBSTONED, duplicate)
        assertTrue(duplicate.shouldAcknowledge)
    }

    @Test
    fun cancellationCommitsATombstoneOnlyAfterSuccess() {
        val resolved = ask.copy(k = "resolved", eid = randomEventId())
        val delivery = PushDeliver(requireNotNull(resolved.eid), "replace", "rq-a", resolved)
        assertEquals(NotificationOutcome.LOCKED, ingress.mqtt(mac, delivery) { NotificationOutcome.LOCKED })
        assertFalse(store.isResolved(mac, "a"))
        assertEquals(NotificationOutcome.CANCELLED, ingress.mqtt(mac, delivery) { NotificationOutcome.CANCELLED })
        assertTrue(store.isResolved(mac, "a"))
        val alert = PushDeliver(requireNotNull(ask.eid), "alert", "rq-a", ask)
        val late = ingress.mqtt(mac, alert) { error("Resolved request") }
        assertEquals(NotificationOutcome.DUPLICATE_OR_TOMBSTONED, late)
        assertTrue(late.shouldAcknowledge)
    }

    @Test
    fun disabledFcmUsesAuthenticatedKindAndLeavesTheEventForMqtt() {
        val fields = data(ask) + mapOf("locKey" to "PUSH_PROBE", "kind" to "probe")
        val push = requireNotNull(EncryptedPush.fromFcm(fields))
        for (mode in listOf(DeliveryMode.FOREGROUND_ONLY, DeliveryMode.BG_MQTT)) {
            store.preferences = store.preferences.copy(deliveryMode = mode)
            val suppressed = ingress.encrypted(push.ah, push.collapseId, PushTransportKind.FCM, { error("Fallback") }) {
                error("FCM disabled")
            }
            assertEquals(NotificationOutcome.INVALID, suppressed)
            val probe = ask.copy(k = "probe", rid = null, eid = randomEventId())
            val bytes = sealPush(key, mac, KID_PAIR, probe)
            val result = ingress.encrypted(bytes, "probe", PushTransportKind.FCM, { error("Invalid") }) {
                assertEquals(DecryptedPush.Kind.PROBE, it.kind)
                NotificationOutcome.POSTED
            }
            assertEquals(NotificationOutcome.POSTED, result)
        }
        val delivery = PushDeliver(requireNotNull(ask.eid), "alert", "rq-a", ask)
        assertEquals(NotificationOutcome.POSTED, ingress.mqtt(mac, delivery) { NotificationOutcome.POSTED })
    }

    @Test
    fun enabledFcmModesAcceptRegularNotifications() {
        for (mode in listOf(DeliveryMode.FCM, DeliveryMode.HYBRID)) {
            store.preferences = store.preferences.copy(deliveryMode = mode)
            val push = sealPush(key, mac, KID_PAIR, ask.copy(eid = randomEventId()))
            val result = ingress.encrypted(push, "rq-a", PushTransportKind.FCM, { error("Invalid") }) {
                NotificationOutcome.POSTED
            }
            assertEquals(NotificationOutcome.POSTED, result)
        }
    }

    @Test
    fun unifiedPushIngressRespectsModeAndAllowsProbes() {
        val alertBytes = sealPush(key, mac, KID_PAIR, ask.copy(eid = randomEventId()))
        for (mode in listOf(DeliveryMode.FOREGROUND_ONLY, DeliveryMode.BG_MQTT, DeliveryMode.FCM)) {
            store.preferences = store.preferences.copy(deliveryMode = mode)
            val suppressed = ingress.encrypted(alertBytes, "rq-a", PushTransportKind.UNIFIED_PUSH, { error("Fallback") }) {
                error("UnifiedPush disabled")
            }
            assertEquals(NotificationOutcome.INVALID, suppressed)
        }
        store.preferences = store.preferences.copy(deliveryMode = DeliveryMode.UNIFIED_PUSH)
        val posted = ingress.encrypted(alertBytes, "rq-a", PushTransportKind.UNIFIED_PUSH, { error("Invalid") }) {
            NotificationOutcome.POSTED
        }
        assertEquals(NotificationOutcome.POSTED, posted)

        val probeBytes = sealPush(key, mac, KID_PAIR, ask.copy(k = "probe", rid = null, eid = randomEventId()))
        val probeResult = ingress.encrypted(probeBytes, "probe", PushTransportKind.UNIFIED_PUSH, { error("Invalid") }) {
            assertEquals(DecryptedPush.Kind.PROBE, it.kind)
            NotificationOutcome.POSTED
        }
        assertEquals(NotificationOutcome.POSTED, probeResult)
    }

    @Test
    fun phoneEngineRetriesTheSameMqttEventUntilThePresenterSucceeds() = runBlocking {
        val delivery = PushDeliver(requireNotNull(ask.eid), "alert", "rq-a", ask)
        val attempts = mutableListOf<NotificationOutcome>()
        var outcome = NotificationOutcome.BLOCKED
        val engine = PhoneEngine(vault, store, nowMs = { now }, onNotificationEvent = { event ->
            BackgroundMqttHost.deliverNotification(event) {
                assertEquals(EngineEvent.NotificationReceived(mac, delivery), it)
                attempts.add(outcome)
                outcome
            }
        })
        try {
            for (failure in listOf(NotificationOutcome.BLOCKED, NotificationOutcome.LOCKED)) {
                outcome = failure
                engine.onIncomingPushDeliver(mac, delivery)
                assertEquals(PushDisposition.ACCEPTED, store.checkPush(mac, ask, delivery.collapseId, now))
            }
            outcome = NotificationOutcome.POSTED
            engine.onIncomingPushDeliver(mac, delivery)
            assertEquals(PushDisposition.DUPLICATE, store.checkPush(mac, ask, delivery.collapseId, now))
            engine.onIncomingPushDeliver(mac, delivery)
            assertEquals(listOf(NotificationOutcome.BLOCKED, NotificationOutcome.LOCKED, NotificationOutcome.POSTED), attempts)
        } finally {
            engine.shutdown()
        }
    }

    @Test
    fun snapshotReconcilesOnlyItsMacWithoutResolvingStaleOrDismissedRequests() {
        val other = randomDeviceId()
        for (rid in listOf("a", "current", "dismissed")) store.setDisplayed(mac, rid, true)
        store.setDisplayed(other, "a", true)
        val cancelled = mutableListOf<Int>()
        val tray = sequenceOf(TrayRequest(1, mac, "a"), TrayRequest(2, mac, "current"), TrayRequest(3, other, "a"))
        reconcileTray(store, mac, setOf("current", "dismissed"), tray) { cancelled.add(it) }
        assertEquals(listOf(1), cancelled)
        assertEquals(listOf("current"), store.displayedRequestIds(mac))
        assertEquals(listOf("a"), store.displayedRequestIds(other))
        assertFalse(store.isResolved(mac, "a"))
        assertFalse(store.isResolved(mac, "dismissed"))
        assertFalse(store.isResolved(other, "a"))
        assertEquals(DecryptedPush(mac, ask), fcm(ask))
    }

    @Test
    fun relayAcceptsLegacyAndMultiProviderHealthButRequiresVersionOne() {
        val relay = PushRelayHttpClient("https://relay.example.invalid")
        val old = relay.parseHealth("""{"ok":true,"v":1,"apns":true}""")
        assertTrue(old.apns)
        assertFalse(old.fcm)
        val current = relay.parseHealth("""{"ok":true,"v":1,"apns":false,"fcm":true,"providers":["fcm"]}""")
        assertTrue(current.fcm)
        assertEquals(listOf("fcm"), current.providers)
        assertThrows(IOException::class.java) { relay.parseHealth("""{"ok":true,"v":2,"apns":true}""") }
        assertThrows(IOException::class.java) { relay.parseHealth("""{"ok":false,"v":1,"apns":true}""") }
    }

    @Test
    fun relayOnlyAllowsLoopbackCleartextInDebugBuilds() {
        PushRelayHttpClient("https://relay.example.invalid/path")
        assertThrows(IllegalArgumentException::class.java) { PushRelayHttpClient("http://relay.example.invalid") }
        assertThrows(IllegalArgumentException::class.java) { PushRelayHttpClient("http://localhost.example.invalid") }
        for (host in listOf("127.0.0.1", "localhost", "[::1]")) {
            assertEquals(BuildConfig.DEBUG, runCatching { PushRelayHttpClient("http://$host:8080") }.isSuccess)
        }
    }

    @Test
    fun romDetectionUsesPublicBuildStringsAndSeparatesHarmonyNext() {
        assertEquals(RomFamily.XIAOMI, RomFamily.detect("Redmi", ""))
        assertEquals(RomFamily.XIAOMI, RomFamily.detect("unknown", "HyperOS"))
        assertEquals(RomFamily.HUAWEI, RomFamily.detect("HUAWEI", "HarmonyOS 4.2"))
        assertEquals(RomFamily.HARMONY_NEXT, RomFamily.detect("HUAWEI", "HarmonyOS NEXT"))
        assertEquals(RomFamily.HARMONY_NEXT, RomFamily.detect("Huawei", "HarmonyOS 5.0"))
        assertEquals(RomFamily.HARMONY_NEXT, RomFamily.detect("Huawei", "HarmonyOS 6.1"))
        assertEquals(RomFamily.COLOR_OS, RomFamily.detect("OPPO", "ColorOS"))
        assertEquals(RomFamily.ORIGIN_OS, RomFamily.detect("vivo", "OriginOS"))
        assertEquals(RomFamily.MAGIC_OS, RomFamily.detect("HONOR", "MagicOS"))
        assertNull(RomFamily.detect("unknown", "Android 15"))
    }
}
