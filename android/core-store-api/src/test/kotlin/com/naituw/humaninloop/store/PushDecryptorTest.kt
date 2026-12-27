package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.KEY_BYTES
import com.naituw.humaninloop.protocol.KID_PAIR
import com.naituw.humaninloop.protocol.PushDeliver
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.protocol.WireType
import com.naituw.humaninloop.protocol.decodeBase64Url
import com.naituw.humaninloop.protocol.encodeBase64Url
import com.naituw.humaninloop.protocol.randomDeviceId
import com.naituw.humaninloop.protocol.randomEventId
import com.naituw.humaninloop.protocol.sealEnvelope
import com.naituw.humaninloop.protocol.sealPush
import com.naituw.humaninloop.protocol.sealPushEnvelope
import com.naituw.humaninloop.store.PushDecryptor.Failure
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertInstanceOf
import org.junit.jupiter.api.Test
import java.io.File
import java.util.stream.IntStream

class PushDecryptorTest {
    private val fixtures = WireCodec.json.parseToJsonElement(
        File(System.getProperty("askhuman.fixtures.dir"), "wire-v1/messages.json").readText(),
    ).jsonObject

    private fun delivery(name: String): PushDeliver {
        val sample = fixtures.getValue("samples").jsonArray.map { it.jsonObject }.single {
            it["type"] == JsonPrimitive(WireType.PUSH_DELIVER) && it["name"] == JsonPrimitive(name)
        }
        return WireCodec.json.decodeFromJsonElement(sample.getValue("body"))
    }

    private val alert = delivery("alert")
    private val plain = alert.payload
    private val now = plain.ts + 15_000
    private val macId = randomDeviceId()
    private val key = ByteArray(KEY_BYTES) { it.toByte() }
    private val vault = InMemoryVault().apply {
        savePairing(PairedMacSecret(macId, "Desktop", m2p = key, p2m = ByteArray(KEY_BYTES), pairedAtMs = now))
    }
    private val store = InMemoryLocalStore { now }
    private val decryptor = PushDecryptor(vault, store) { now }

    private fun sealed(payload: PushPlain = plain) = sealPush(key, macId, KID_PAIR, payload)

    @Test
    fun opensVersionlessRelayEnvelopeAndPreservesAuthenticatedEventId() {
        val fields = WireCodec.json.parseToJsonElement(sealed().decodeToString()).jsonObject
        val data = mapOf("ah" to JsonObject(fields - "v").toString(), "collapseId" to alert.collapseId)
        val push = assertInstanceOf(DecryptedPush::class.java, decryptor.decrypt(data))
        assertEquals(DecryptedPush(macId, plain), push)
        assertEquals(DecryptedPush.Kind.ASK, push.kind)
        assertEquals(alert.eventId, push.plain.eid)
        assertEquals(Failure.DUPLICATE, decryptor.acceptMqtt(macId, alert))
    }

    @Test
    fun probeUsesAuthenticatedTextAndCannotArriveOverMqtt() {
        val probe = WireCodec.json.decodeFromJsonElement<PushPlain>(fixtures.getValue("probePlain"))
        val mqtt = PushDeliver(requireNotNull(probe.eid), "alert", "probe", probe)
        assertEquals(Failure.MALFORMED, decryptor.acceptMqtt(macId, mqtt))
        val push = assertInstanceOf(DecryptedPush::class.java, decryptor.decrypt(sealed(probe)))
        assertEquals(DecryptedPush.Kind.PROBE, push.kind)
        assertEquals("probe-1", push.probeNonce)
        assertEquals(probe, push.plain)
    }

    @Test
    fun rejectsUntrustedEnvelopesBeforeRememberingAnyEvent() {
        assertEquals(Failure.NO_PAYLOAD, decryptor.decrypt(emptyMap()))
        assertEquals(Failure.MALFORMED, decryptor.decrypt(mapOf("ah" to "{}")))
        val fields = WireCodec.json.parseToJsonElement(sealed().decodeToString()).jsonObject
        fun change(field: String, value: JsonPrimitive) =
            JsonObject(fields + (field to value)).toString().encodeToByteArray()
        assertEquals(Failure.MALFORMED, decryptor.decrypt(change("v", JsonPrimitive(2))))
        assertEquals(Failure.UNKNOWN_MAC, decryptor.decrypt(change("f", JsonPrimitive(randomDeviceId()))))
        assertEquals(Failure.NOT_AUTHENTIC, decryptor.decrypt(sealPush(key, macId, 2, plain)))
        val ciphertext = decodeBase64Url(fields.getValue("c").jsonPrimitive.content)
        ciphertext[0] = (ciphertext[0].toInt() xor 1).toByte()
        assertEquals(Failure.NOT_AUTHENTIC, decryptor.decrypt(change("c", JsonPrimitive(encodeBase64Url(ciphertext)))))
        val mqtt = sealEnvelope(key, "topic", macId, KID_PAIR, WireCodec.json.encodeToString(plain).encodeToByteArray())
        assertEquals(Failure.NOT_AUTHENTIC, decryptor.decrypt(mqtt))
        val malformed = sealPushEnvelope(key, macId, KID_PAIR, "{}".encodeToByteArray())
        assertEquals(Failure.MALFORMED, decryptor.decrypt(malformed))
        assertEquals(Failure.MALFORMED, decryptor.acceptMqtt(macId, alert.copy(eventId = randomEventId())))
        assertEquals(DecryptedPush(macId, plain), decryptor.decrypt(sealed()))
    }

    @Test
    fun acceptsExactFreshnessBoundsAndRejectsBothSidesWithoutConsumingTheId() {
        val oldest = now - 3_600_000
        val newest = now + 300_000
        for (ts in listOf(oldest - 1, newest + 1, Long.MIN_VALUE, Long.MAX_VALUE)) {
            assertEquals(Failure.STALE, decryptor.decrypt(sealed(plain.copy(ts = ts))))
        }
        assertEquals(Failure.STALE, decryptor.acceptMqtt(macId, alert.copy(payload = plain.copy(ts = oldest - 1))))
        for (ts in listOf(oldest, newest)) {
            val payload = plain.copy(ts = ts, eid = if (ts == oldest) plain.eid else randomEventId())
            assertEquals(DecryptedPush(macId, payload), decryptor.decrypt(sealed(payload)))
        }
    }

    @Test
    fun mqttAndFcmShareOneAtomicDeduplicationDecision() {
        val bytes = sealed()
        val results = IntStream.range(0, 16).parallel().mapToObj {
            if (it % 2 == 0) decryptor.acceptMqtt(macId, alert) else decryptor.decrypt(bytes)
        }.toList()
        assertEquals(1, results.count { it is DecryptedPush })
        assertEquals(15, results.count { it == Failure.DUPLICATE })
        assertEquals(Failure.DUPLICATE, decryptor.decrypt(sealed(plain.copy(ts = now)), "another-collapse"))
    }

    @Test
    fun legacyDeduplicationIncludesMacCollapseKindAndTimestamp() {
        val legacy = plain.copy(eid = null)
        val bytes = sealed(legacy)
        assertEquals(DecryptedPush(macId, legacy), decryptor.decrypt(bytes, "rq-a"))
        assertEquals(Failure.DUPLICATE, decryptor.decrypt(sealed(legacy), "rq-a"))
        assertEquals(DecryptedPush(macId, legacy), decryptor.decrypt(bytes, "rq-b"))
        val note = legacy.copy(k = "note")
        assertEquals(DecryptedPush(macId, note), decryptor.decrypt(sealed(note), "rq-a"))
        val later = legacy.copy(ts = now)
        assertEquals(DecryptedPush(macId, later), decryptor.decrypt(sealed(later), "rq-a"))
        val other = randomDeviceId()
        vault.savePairing(vault.pairings.getValue(macId).copy(macId = other))
        assertEquals(DecryptedPush(other, legacy), decryptor.decrypt(sealPush(key, other, KID_PAIR, legacy), "rq-a"))
    }

    @Test
    fun withdrawalReachesPresenterButLaterAlertsForTheRequestAreSuppressed() {
        val withdrawal = delivery("withdrawal")
        val rid = requireNotNull(plain.rid)
        store.setDisplayed(macId, rid, true)
        assertEquals(DecryptedPush(macId, withdrawal.payload), decryptor.acceptMqtt(macId, withdrawal))
        assertEquals(emptyList<String>(), store.displayedRequestIds(macId))
        assertEquals(Failure.ALREADY_RESOLVED, decryptor.decrypt(sealed()))
        assertEquals(Failure.ALREADY_RESOLVED, decryptor.decrypt(sealed(plain.copy(eid = null))))
        val follow = plain.copy(k = "follow.done", eid = randomEventId())
        assertEquals(DecryptedPush(macId, follow), decryptor.decrypt(sealed(follow)))
    }
}
