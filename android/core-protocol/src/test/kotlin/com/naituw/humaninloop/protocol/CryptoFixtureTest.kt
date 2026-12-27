package com.naituw.humaninloop.protocol

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import java.util.HexFormat

class CryptoFixtureTest {
    private val root = fixture("wire-v1/crypto.json")
    private val pair = root.getValue("pair").jsonObject
    private val sender = pair.string("macId")
    private val key = pair.getValue("keys").jsonObject.hex("m2p")
    private val topic = topicDown("askhuman01", pair.string("phoneId"))

    private fun JsonObject.hex(field: String): ByteArray = HexFormat.of().parseHex(string(field))

    @TestFactory
    fun base32() = root.cases("base32").map { row ->
        dynamicTest("base32 " + row.string("hex")) {
            assertEquals(row.string("text"), encodeBase32(row.hex("hex")))
            assertArrayEquals(row.hex("hex"), decodeBase32(row.string("text")))
        }
    }

    @TestFactory
    fun base64Url() = root.cases("base64url").map { row ->
        dynamicTest("base64url " + row.string("hex")) {
            assertEquals(row.string("text"), encodeBase64Url(row.hex("hex")))
            assertArrayEquals(row.hex("hex"), decodeBase64Url(row.string("text")))
        }
    }

    @Test
    fun strictAlphabetsAndUnusedBits() {
        for (bad in listOf("MY", "my=", "a", "mz", "0a", "aaa")) {
            assertThrows(IllegalArgumentException::class.java) { decodeBase32(bad) }
        }
        for (bad in listOf("AA==", "AB", "A", "+///", "AA\n")) {
            assertThrows(IllegalArgumentException::class.java) { decodeBase64Url(bad) }
        }
    }

    @Test
    fun keyAgreementAndDerivation() {
        assertEquals(PROTO_VERSION, root.int("version"))
        val x = root.getValue("x25519").jsonObject
        val mac = X25519KeyPair(x.hex("macPrivate"))
        val phone = X25519KeyPair(x.hex("phonePrivate"))
        assertArrayEquals(x.hex("macPublic"), mac.publicKey)
        assertArrayEquals(x.hex("phonePublic"), phone.publicKey)
        val shared = mac.sharedSecret(phone.publicKey)
        assertArrayEquals(x.hex("shared"), shared)
        assertArrayEquals(shared, phone.sharedSecret(mac.publicKey))

        val ticket = root.getValue("ticket").jsonObject
        val secret = ticket.hex("ticketSecret")
        val ticketId = ticket.string("ticketId")
        assertArrayEquals(ticket.hex("key"), ticketKey(secret, ticketId))
        assertArrayEquals(pair.hex("ticketSecret"), secret)
        assertEquals(pair.string("ticketId"), ticketId)
        assertArrayEquals(pair.hex("shared"), shared)
        assertArrayEquals(pair.hex("macPublic"), mac.publicKey)
        assertArrayEquals(pair.hex("phonePublic"), phone.publicKey)
        val keys = derivePairKeys(
            shared, secret, sender, pair.string("phoneId"), ticketId, mac.publicKey, phone.publicKey,
        )
        val expected = pair.getValue("keys").jsonObject
        assertArrayEquals(expected.hex("m2p"), keys.m2p)
        assertArrayEquals(expected.hex("p2m"), keys.p2m)
        assertArrayEquals(expected.hex("sas"), keys.sas)
        assertEquals(pair.string("sasCode"), sasCode(keys.sas))
        assertEquals("030748", sasCode(ByteArray(32) { 50 }))
        assertEquals("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", sha256Hex("abc".toByteArray()))
    }

    @Test
    fun ephemeralAgreementRequiresContributoryPeer() {
        val a = X25519KeyPair()
        val b = X25519KeyPair()
        assertArrayEquals(a.sharedSecret(b.publicKey), b.sharedSecret(a.publicKey))
        for (bad in listOf(ByteArray(32), ByteArray(32).apply { this[0] = 1 }, ByteArray(31))) {
            assertThrows(IllegalArgumentException::class.java) { a.sharedSecret(bad) }
        }
    }

    @TestFactory
    fun envelopes() = listOf(
        "envelopes", "binaryEnvelopes", "compressedEnvelopes", "compressedBinaryEnvelopes",
    ).flatMap { group ->
        val binary = group.contains("binary", ignoreCase = true)
        val compressed = group.startsWith("compressed")
        root.cases(group).map { row ->
            dynamicTest(row.string("name")) {
                val push = row.string("scope") == "push"
                val bytes = if (binary) row.hex("envelope") else row.string("envelope").toByteArray()
                val frame = parseFrame(bytes)
                val key = row.hex("key")
                val sender = row.string("from")
                val kid = row.int("kid")
                val nonce = row.hex("nonce")
                val plain = row.string("plaintext").toByteArray()
                assertEquals(sender, frame.sender)
                assertEquals(kid, frame.kid)
                assertEquals(binary, frame.binary)
                assertEquals(compressed, frame.compressed)
                assertArrayEquals(nonce, frame.nonce)
                assertArrayEquals(bytes, if (binary) frame.encodeBinary() else frame.encodeJson())

                if (push) {
                    assertArrayEquals(plain, openPushEnvelope(key, bytes))
                    assertArrayEquals(bytes, sealPushEnvelope(key, sender, kid, plain, nonce))
                    assertThrows(AuthenticationException::class.java) { openEnvelope(key, topic, frame) }
                } else {
                    val topic = row.string("topic")
                    val format = if (binary) WireFormat.BINARY else WireFormat.JSON
                    assertArrayEquals(plain, openEnvelope(key, topic, frame))
                    assertTrue(openMessage(key, topic, frame) is OpenedMessage.Message)
                    assertThrows(AuthenticationException::class.java) { openEnvelope(key, "$topic/other", frame) }
                    assertThrows(IllegalArgumentException::class.java) { openPushEnvelope(key, frame) }
                    val sealed = sealEnvelope(key, topic, sender, kid, plain, format, compressed, nonce)
                    if (compressed) {
                        // Different DEFLATE encoders can choose different blocks.
                        assertTrue(parseFrame(sealed).compressed)
                        assertArrayEquals(plain, openEnvelope(key, topic, sealed))
                        val unmarked = if (binary) bytes.copyOf().apply { this[1] = 0 }
                        else bytes.decodeToString().replace(",\"z\":1", "").toByteArray()
                        assertThrows(AuthenticationException::class.java) { openEnvelope(key, topic, unmarked) }
                    } else {
                        assertArrayEquals(bytes, sealed)
                    }
                }
            }
        }
    }

    @TestFactory
    fun blobFrames() = root.cases("blobFrames").map { row ->
        dynamicTest(row.string("name")) {
            val wire = row.hex("frame")
            val frame = parseFrame(wire)
            assertTrue(frame.binary)
            assertFalse(frame.compressed)
            assertEquals(row.string("from"), frame.sender)
            assertEquals(row.int("kid"), frame.kid)
            assertArrayEquals(row.hex("nonce"), frame.nonce)
            val key = row.hex("key")
            val topic = row.string("topic")
            val blob = openBlob(key, topic, wire)
            assertEquals(row.string("head"), WireCodec.json.encodeToString(blob.head))
            assertArrayEquals(row.hex("bytes"), blob.bytes)
            val chunk = WireCodec.decode(blob.head)
            when (chunk) {
                is AssetChunk -> assertEquals("", chunk.data)
                is UploadChunk -> assertEquals("", chunk.data)
                else -> error("Unexpected blob type")
            }
            assertEquals(blob.head, WireCodec.blobHeader(chunk, blob.head.ts, blob.head.i))
            assertArrayEquals(wire, sealBlob(key, topic, frame.sender, frame.kid, blob.head, blob.bytes, frame.nonce))
            assertThrows(AuthenticationException::class.java) { openBlob(key, "$topic/other", wire) }
        }
    }

    @TestFactory
    fun malformedFrames() = root.cases("malformedFrames").also { assertEquals(23, it.size) }.map { row ->
        dynamicTest(row.string("name")) {
            val wire = row.hex("frame")
            val key = row.hex("key")
            val topic = row.string("topic")
            assertThrows(IllegalArgumentException::class.java) { openMessage(key, topic, wire) }
        }
    }

    @Test
    fun inflationBudgetAndTruncatedStream() {
        val limit = ByteArray(MAX_PLAINTEXT_BYTES)
        assertArrayEquals(limit, rawInflate(rawDeflate(limit)))
        assertArrayEquals(byteArrayOf(), rawInflate(rawDeflate(byteArrayOf())))
        val bomb = rawDeflate(ByteArray(MAX_PLAINTEXT_BYTES + 1))
        assertThrows(IllegalArgumentException::class.java) { rawInflate(bomb) }
        val nonce = ByteArray(NONCE_BYTES)
        val aad = mqttAad(topic, sender, 1, compressed = true)
        val ciphertext = aeadSeal(key, nonce, aad, bomb)
        val env = Envelope(f = sender, k = 1, n = encodeBase64Url(nonce), c = encodeBase64Url(ciphertext), z = 1)
        val wire = WireCodec.json.encodeToString(env).toByteArray()
        assertThrows(IllegalArgumentException::class.java) { openEnvelope(key, topic, wire) }
        assertThrows(IllegalArgumentException::class.java) { rawInflate(bomb.copyOf(bomb.size / 2)) }
        assertThrows(IllegalArgumentException::class.java) { rawInflate(byteArrayOf(7)) }
    }

    @Test
    fun strictJsonMarkerAndVersion() {
        val json = root.cases("envelopes").first().string("envelope")
        for (marker in listOf("true", "null", "0", "2", "1.0", "\"1\"")) {
            val altered = json.dropLast(1) + ",\"z\":$marker}"
            assertThrows(IllegalArgumentException::class.java) { parseFrame(altered.toByteArray()) }
        }
        val future = json.replace("\"v\":1", "\"v\":2").toByteArray()
        assertThrows(IllegalArgumentException::class.java) { parseFrame(future) }
        assertThrows(IllegalArgumentException::class.java) { parsePushFrame(future) }
        val marked = root.cases("compressedEnvelopes").single().string("envelope").toByteArray()
        assertThrows(IllegalArgumentException::class.java) { parsePushFrame(marked) }
    }

    @Test
    fun blobsCannotBeCompressedOrPushed() {
        val head = WireCodec.blobHeader(UploadChunk("u", 0uL), 1)
        val blob = encodeBlob(head, byteArrayOf(1))
        val nonce = ByteArray(NONCE_BYTES)
        val aad = mqttAad(topic, sender, KID_PAIR, compressed = true)
        val data = aeadSeal(key, nonce, aad, rawDeflate(blob))
        val frame = Envelope(f = sender, k = KID_PAIR, n = encodeBase64Url(nonce), c = encodeBase64Url(data), z = 1)
        val wire = WireCodec.json.encodeToString(frame).toByteArray()
        assertThrows(IllegalArgumentException::class.java) { openMessage(key, topic, wire) }
        assertThrows(IllegalArgumentException::class.java) { sealPushEnvelope(key, sender, KID_PAIR, blob) }
    }

    @Test
    fun sizeLimitsAndBinaryFallback() {
        val tooLarge = ByteArray(MAX_ENVELOPE_BYTES + 1)
        assertThrows(IllegalArgumentException::class.java) { parseFrame(tooLarge) }
        tooLarge[0] = BINARY_MAGIC
        assertThrows(IllegalArgumentException::class.java) { parseFrame(tooLarge) }
        assertThrows(IllegalArgumentException::class.java) { sealEnvelope(key, topic, sender, 1, tooLarge) }
        val header = WireCodec.blobHeader(UploadChunk("u", 0uL), 1)
        val full = ByteArray(ASSET_CHUNK_BYTES)
        assertArrayEquals(full, decodeBlob(encodeBlob(header, full)).bytes)
        assertThrows(IllegalArgumentException::class.java) { encodeBlob(header, full + 1.toByte()) }
        val hugeHeader = header.copy(i = "x".repeat(MAX_BLOB_HEADER_BYTES))
        assertThrows(IllegalArgumentException::class.java) { encodeBlob(hugeHeader, full) }
        for ((id, kid) in listOf("noncanonical" to 1, sender to 65536, "b".repeat(26) to 1)) {
            val bytes = sealMessage(key, topic, id, kid, WireCodec.plain(Ping(1), 1), WireFormat.BINARY)
            assertFalse(parseFrame(bytes).binary)
            assertEquals(Ping(1), WireCodec.decode(openMessage(key, topic, bytes).head))
        }
    }
}
