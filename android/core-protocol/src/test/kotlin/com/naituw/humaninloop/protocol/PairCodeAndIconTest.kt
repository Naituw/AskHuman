package com.naituw.humaninloop.protocol

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class PairCodeAndIconTest {
    private val broker = BrokerConnection(
        host = "broker.example.com",
        port = 8883,
        wsPort = 8084,
        username = "abc123",
        password = "p@ss/word+==",
        relayUrl = "https://relay.example.com/askhuman",
    )

    private val pair = PairCode(
        host = broker.host,
        port = broker.port,
        wsPort = broker.wsPort,
        username = broker.username,
        password = broker.password,
        relayUrl = broker.relayUrl,
        macId = randomDeviceId(),
        macName = "Demo Mac",
        ticketId = randomTicketId(),
        ticketSecret = encodeBase64Url(ByteArray(32) { 7 }),
        macPubKey = encodeBase64Url(X25519KeyPair().publicKey),
        expiresAt = 1001,
    )

    private fun body(code: String) =
        Json.parseToJsonElement(decodeBase64Url(code.substringAfter('.')).decodeToString()).jsonObject

    @Test
    fun pairCodeWireShapeAndExpiry() {
        val code = pair.encode()
        assertTrue(code.startsWith("ahpair1."))
        assertEquals(setOf("v", "h", "p", "w", "u", "pw", "r", "m", "mn", "t", "ts", "ek", "x"), body(code).keys)
        assertEquals(pair, PairCode.decode(" $code\n", nowSecs = 1000))
        assertEquals(broker, pair.broker)
        assertFalse(pair.isDirect)
        assertFalse(pair.toString().contains(pair.ticketSecret))
        assertThrows(IllegalArgumentException::class.java) { PairCode.decode(code, nowSecs = 1001) }
    }

    @Test
    fun directPairCodeWireShapeAndValidation() {
        val direct = PairCode(
            host = "",
            port = 0,
            wsPort = 0,
            username = DIRECT_USER,
            password = "",
            relayUrl = "https://relay.example.com/askhuman",
            macId = pair.macId,
            macName = "Studio Mac",
            ticketId = pair.ticketId,
            ticketSecret = pair.ticketSecret,
            macPubKey = pair.macPubKey,
            expiresAt = 1001,
            directMode = true,
            directHosts = listOf("192.0.2.10", "fd00::1"),
            directPort = 48791,
            directFixedHost = "studio.example",
        )
        val encoded = direct.encode()
        val decoded = PairCode.decode(encoded, nowSecs = 1000)
        assertEquals(direct, decoded)
        assertTrue(decoded.isDirect)
        assertNull(decoded.broker)
        assertEquals(48791, decoded.directPort)
        assertEquals(listOf("192.0.2.10", "fd00::1"), decoded.directHosts)
        assertEquals("studio.example", decoded.directFixedHost)
        assertTrue(body(encoded).keys.containsAll(setOf("dm", "dh", "dp", "df")))

        // Missing or zero direct port, wrong user, or plaintext public relay must fail.
        val fields = body(encoded)
        for ((field, value) in listOf(
            "dp" to JsonPrimitive(0),
            "u" to JsonPrimitive("notdirect"),
            "r" to JsonPrimitive("http://relay.example.com"),
        )) {
            val bad = PairCode.PREFIX + encodeBase64Url(JsonObject(fields + (field to value)).toString().toByteArray())
            assertThrows(IllegalArgumentException::class.java) { PairCode.decode(bad, nowSecs = 1000) }
        }
    }

    @Test
    fun connectionWireShapeAndWhitespace() {
        val code = broker.encode()
        assertTrue(code.startsWith("ahconn1."))
        assertEquals(setOf("v", "h", "p", "w", "u", "pw", "r"), body(code).keys)
        assertFalse('=' in code)
        assertEquals(broker, BrokerConnection.decode(" $code\n"))
        val padded = broker.copy(host = " broker.example.com ", username = " abc123 ", password = " p ", relayUrl = "")
        assertEquals(broker.copy(password = " p ", relayUrl = ""), BrokerConnection.decode(padded.encode()))
        assertFalse(broker.toString().contains(broker.password))
    }

    @Test
    fun invalidPairingFieldsAreRejected() {
        val fields = body(pair.encode())
        for ((field, value) in mapOf("m" to "bad", "t" to "A".repeat(26), "ts" to "AA", "ek" to "???")) {
            val data = JsonObject(fields + (field to JsonPrimitive(value)))
            val code = PairCode.PREFIX + encodeBase64Url(data.toString().toByteArray())
            assertThrows(IllegalArgumentException::class.java) { PairCode.decode(code, nowSecs = 1000) }
        }
        assertThrows(IllegalArgumentException::class.java) { PairCode.decode(broker.encode(), nowSecs = 1000) }
    }

    @Test
    fun invalidBrokerSettingsAndPrefixesAreRejected() {
        for (bad in listOf("", "ahconn1.", "ahconn1.%%%", "ahconn1.e30", pair.encode())) {
            assertThrows(IllegalArgumentException::class.java) { BrokerConnection.decode(bad) }
        }
        val fields = body(broker.encode())
        for ((field, value) in listOf(
            "h" to JsonPrimitive(" "),
            "u" to JsonPrimitive("bad/user"),
            "v" to JsonPrimitive(2),
            "p" to JsonPrimitive(-1),
            "w" to JsonPrimitive(65536),
            "r" to JsonPrimitive("http://relay.example.com"),
        )) {
            val data = JsonObject(fields + (field to value))
            val code = BrokerConnection.PREFIX + encodeBase64Url(data.toString().toByteArray())
            assertThrows(IllegalArgumentException::class.java) { BrokerConnection.decode(code) }
        }
        // Disabling both TLS and WSS must fail, while disabling only one (e.g. Cloudflare Workers WSS-only) is valid.
        val bothZero = BrokerConnection.PREFIX + encodeBase64Url(
            JsonObject(fields + ("p" to JsonPrimitive(0)) + ("w" to JsonPrimitive(0))).toString().toByteArray(),
        )
        assertThrows(IllegalArgumentException::class.java) { BrokerConnection.decode(bothZero) }
        val wssOnly = BrokerConnection.PREFIX + encodeBase64Url(
            JsonObject(fields + ("p" to JsonPrimitive(0)) + ("w" to JsonPrimitive(443))).toString().toByteArray(),
        )
        assertEquals(0, BrokerConnection.decode(wssOnly).port)
        assertEquals(443, BrokerConnection.decode(wssOnly).wsPort)
    }

    @Test
    fun topicsAndRandomIds() {
        val user = broker.username
        val phone = randomDeviceId()
        for (id in listOf(phone, pair.macId, pair.ticketId)) {
            assertTrue(isValidId(id))
            assertEquals(16, decodeBase32(id).size)
        }
        for (id in listOf(randomEventId(), randomMsgId())) {
            assertEquals(22, id.length)
            assertEquals(16, decodeBase64Url(id).size)
        }
        assertTrue(isValidBrokerUser("A1".repeat(32)))
        for (bad in listOf("", "x".repeat(65), "x+y", "#", "/", "é")) assertFalse(isValidBrokerUser(bad))
        assertEquals("ah/$user/p/${pair.ticketId}", topicPair(user, pair.ticketId))
        assertEquals("ah/$user/d/$phone", topicDown(user, phone))
        assertEquals("ah/$user/u/${pair.macId}", topicUp(user, pair.macId))
        assertEquals("ah/$user/s/+", topicPresenceFilter(user))
        assertEquals("ah/$user/t/test", topicTest(user, "test"))
        assertEquals(phone, presenceDevice(user, topicPresence(user, phone)))
        assertNull(presenceDevice(user, "ah/$user/s/"))
        assertNull(presenceDevice(user, "ah/$user/s/a/b"))
        assertNull(presenceDevice(user, "ah/other/s/$phone"))
    }

    @Test
    fun canonicalIcons() {
        val names = listOf(
            "macbook", "mac-mini", "mac-studio", "imac", "mac-pro", "pc", "server", "cloud",
            "iphone", "ipad", "android-phone", "android-tablet",
        )
        assertEquals(names, DeviceIcon.entries.map { it.id })
        for (icon in DeviceIcon.entries) assertEquals(icon, DeviceIcon.normalize("  " + icon.id.uppercase() + "\n"))
        assertEquals(DeviceIcon.ANDROID_PHONE, DeviceIcon.normalize("Android-Phone"))
        assertEquals(DeviceIcon.ANDROID_TABLET, DeviceIcon.normalize("android-tablet"))
        for (bad in listOf(null, "", "macbook-pro", "android")) assertNull(DeviceIcon.normalize(bad))
    }
}
