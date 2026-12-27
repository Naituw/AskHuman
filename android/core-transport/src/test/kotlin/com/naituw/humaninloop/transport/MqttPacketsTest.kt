package com.naituw.humaninloop.transport

import com.naituw.humaninloop.protocol.MAX_ENVELOPE_BYTES
import okio.Buffer
import okio.ForwardingSource
import okio.buffer
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class MqttPacketsTest {
    private fun bytes(vararg values: Int) = ByteArray(values.size) { values[it].toByte() }

    private fun roundTrip(packet: MqttPacket) = MqttPackets.decode(MqttPackets.encode(packet))

    @Test
    fun variableLengthBoundaries() {
        val fixtures = mapOf(
            0 to bytes(0),
            127 to bytes(127),
            128 to bytes(128, 1),
            16383 to bytes(255, 127),
            16384 to bytes(128, 128, 1),
            2097151 to bytes(255, 255, 127),
            2097152 to bytes(128, 128, 128, 1),
            268435455 to bytes(255, 255, 255, 127),
        )
        for ((n, expected) in fixtures) {
            assertArrayEquals(expected, MqttPackets.encodeRemainingLength(n))
            assertEquals(n, MqttPackets.readRemainingLength(Buffer().write(expected)))
        }
        for (n in listOf(-1, 268435456)) {
            assertThrows(IllegalArgumentException::class.java) { MqttPackets.encodeRemainingLength(n) }
        }
        for (n in listOf(127, 128, 16383, 16384)) {
            val packet = MqttPacket.Publish("t", ByteArray(n - 3))
            val frame = MqttPackets.encode(packet)
            assertArrayEquals(bytes(0x30) + fixtures.getValue(n), frame.copyOf(frame.size - n))
            assertArrayEquals(packet.payload, (MqttPackets.decode(frame) as MqttPacket.Publish).payload)
        }
    }

    @Test
    fun connectCleanSessionCredentialsAndBinaryRetainedWill() {
        val bare = MqttPacket.Connect("c", "u", "p", 60)
        val header = bytes(0, 4, 77, 81, 84, 84, 4)
        val credentials = bytes(0, 1, 117, 0, 1, 112)
        assertArrayEquals(
            bytes(0x10, 19) + header + bytes(0xc2, 0, 60, 0, 1, 99) + credentials,
            MqttPackets.encode(bare),
        )
        assertNull((roundTrip(bare) as MqttPacket.Connect).willTopic)
        val packet = MqttPacket.Connect("c", "u", "p", 300, "t", bytes(0, 255))
        assertArrayEquals(
            bytes(0x10, 26) + header + bytes(0xee, 1, 44, 0, 1, 99, 0, 1, 116, 0, 2, 0, 255) + credentials,
            MqttPackets.encode(packet),
        )
        val decoded = roundTrip(packet) as MqttPacket.Connect
        assertEquals("c", decoded.clientId)
        assertEquals("u", decoded.username)
        assertEquals("p", decoded.password)
        assertEquals(300, decoded.keepAliveSecs)
        assertEquals("t", decoded.willTopic)
        assertArrayEquals(bytes(0, 255), decoded.willPayload)
        for (index in listOf(0, 8, 9)) {
            val malformed = MqttPackets.encode(packet)
            malformed[index] = (malformed[index].toInt() xor 1).toByte()
            assertThrows(IllegalArgumentException::class.java) { MqttPackets.decode(malformed) }
        }
    }

    @Test
    fun controlPacketsAndRefusalCodes() {
        for (code in 0..5) {
            val ack = roundTrip(MqttPacket.ConnAck(code)) as MqttPacket.ConnAck
            assertEquals(code, ack.returnCode)
            assertEquals(code == 4 || code == 5, ack.isPermanentAuthOrQuotaFailure)
        }
        val filters = listOf("ah/u/s/+", "ah/u/d/#")
        for (packet in listOf(
            MqttPacket.PubAck(65535),
            MqttPacket.Subscribe(123, filters),
            MqttPacket.SubAck(123, listOf(1, 0x80)),
            MqttPacket.Unsubscribe(256, filters),
            MqttPacket.UnsubAck(256),
            MqttPacket.PingReq,
            MqttPacket.PingResp,
            MqttPacket.Disconnect,
        )) {
            assertEquals(packet, roundTrip(packet))
        }
        assertArrayEquals(bytes(0x82, 6, 0, 1, 0, 1, 43, 1), MqttPackets.encode(MqttPacket.Subscribe(1, listOf("+"))))
        assertArrayEquals(bytes(0xa2, 5, 0, 2, 0, 1, 35), MqttPackets.encode(MqttPacket.Unsubscribe(2, listOf("#"))))
    }

    @Test
    fun publishQosFlagsUtf8AndFullEnvelope() {
        val small = MqttPacket.Publish("t", bytes(1, 2, 3), retained = true)
        assertArrayEquals(bytes(0x31, 6, 0, 1, 116, 1, 2, 3), MqttPackets.encode(small))
        val decoded = roundTrip(small) as MqttPacket.Publish
        assertEquals(0, decoded.qos)
        assertNull(decoded.packetId)
        assertTrue(decoded.retained)
        assertFalse(decoded.dup)
        val payload = ByteArray(MAX_ENVELOPE_BYTES) { it.toByte() }
        val large = MqttPacket.Publish("ah/u/d/📱", payload, retained = true, packetId = 65535, dup = true)
        val frame = MqttPackets.encode(large)
        assertEquals(0x3b, frame.first().toInt())
        val result = MqttPackets.decode(frame) as MqttPacket.Publish
        assertEquals(1, result.qos)
        assertEquals(large.topic, result.topic)
        assertEquals(65535, result.packetId)
        assertTrue(result.retained && result.dup)
        assertArrayEquals(payload, result.payload)
    }

    @Test
    fun maximumIncludesFixedAndVariableHeaders() {
        val payload = ByteArray(MAX_MQTT_PACKET_BYTES - 9)
        val packet = MqttPacket.Publish("t", payload, packetId = 1)
        assertEquals(MAX_MQTT_PACKET_BYTES, MqttPackets.encode(packet).size)
        assertArrayEquals(payload, (roundTrip(packet) as MqttPacket.Publish).payload)
        assertThrows(IllegalArgumentException::class.java) {
            MqttPackets.encode(MqttPacket.Publish("tt", payload, packetId = 1))
        }
        val prefix = bytes(0x30) + MqttPackets.encodeRemainingLength(MAX_MQTT_PACKET_BYTES - 3)
        val error = assertThrows(IllegalArgumentException::class.java) { MqttPackets.decode(prefix) }
        assertEquals("MQTT packet too large", error.message)
    }

    @Test
    fun streamCanSplitOrCombineAnyPackets() {
        val packets = listOf(MqttPacket.ConnAck(0), MqttPacket.Subscribe(5, listOf("a".repeat(200))), MqttPacket.PingResp)
        for (chunkSize in listOf(1L, 3L, 512L)) {
            val buffer = Buffer()
            for (packet in packets) buffer.write(MqttPackets.encode(packet))
            val source = object : ForwardingSource(buffer) {
                override fun read(sink: Buffer, byteCount: Long) = super.read(sink, minOf(chunkSize, byteCount))
            }.buffer()
            for (packet in packets) assertEquals(packet, MqttPackets.read(source))
            assertTrue(source.exhausted())
        }
    }

    @Test
    fun malformedFramesAreRejectedWithoutConsumingTheNextPacket() {
        for (bad in listOf(
            bytes(), bytes(0xc0), bytes(0xc0, 128), bytes(0xc0, 128, 0),
            bytes(0x30, 128, 128, 128, 128, 0), bytes(0xf0, 0),
            bytes(0x20, 2, 1, 0), bytes(0x20, 2, 0, 6), bytes(0x20, 1, 0),
            bytes(0x34, 3, 0, 1, 97), bytes(0x38, 3, 0, 1, 97),
            bytes(0x30, 2, 0, 0), bytes(0x30, 3, 0, 1, 43), bytes(0x30, 3, 0, 1, 0),
            bytes(0x30, 3, 0, 1, 255), bytes(0x30, 3, 0, 2, 97),
            bytes(0x32, 3, 0, 1, 97), bytes(0x32, 5, 0, 1, 97, 0, 0),
            bytes(0x40, 2, 0, 0), bytes(0x41, 2, 0, 1), bytes(0x40, 3, 0, 1, 0),
            bytes(0x82, 2, 0, 1), bytes(0x82, 6, 0, 1, 0, 1, 43, 2),
            bytes(0x90, 2, 0, 1), bytes(0x90, 3, 0, 1, 3), bytes(0xa2, 2, 0, 1),
            bytes(0xb0, 2, 0), bytes(0xc0, 1, 0), bytes(0xd1, 0), bytes(0xe0, 0, 0),
        )) {
            assertThrows(IllegalArgumentException::class.java, { MqttPackets.decode(bad) }, bad.contentToString())
        }
        val source = Buffer().write(bytes(0x30, 2, 0, 1, 0xc0, 0))
        assertThrows(IllegalArgumentException::class.java) { MqttPackets.read(source) }
        assertEquals(MqttPacket.PingReq, MqttPackets.read(source))
    }

    @Test
    fun invalidOutboundFieldsCannotBeTruncatedOrSilentlyReplaced() {
        for (topic in listOf("", "+", "a/#", "a\u0000", "\ud800", "é".repeat(32768))) {
            assertThrows(IllegalArgumentException::class.java) { MqttPackets.encode(MqttPacket.Publish(topic, bytes())) }
        }
        for (filter in listOf("", "a/#/b", "a+", "b/#x")) {
            assertThrows(IllegalArgumentException::class.java) { MqttPacket.Subscribe(1, listOf(filter)) }
        }
        for (id in listOf(-1, 0, 65536)) {
            assertThrows(IllegalArgumentException::class.java) { MqttPackets.encode(MqttPacket.PubAck(id)) }
        }
        assertThrows(IllegalArgumentException::class.java) {
            MqttPackets.encode(MqttPacket.Connect("c", "u", "p", 30, "t", ByteArray(65536)))
        }
    }
}
