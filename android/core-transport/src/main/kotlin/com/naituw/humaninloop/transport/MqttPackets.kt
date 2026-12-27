package com.naituw.humaninloop.transport

import okio.Buffer
import okio.BufferedSource
import java.io.EOFException
import java.nio.charset.CharacterCodingException

const val MAX_MQTT_PACKET_BYTES = 1_048_576
private const val MAX_REMAINING_LENGTH = 268_435_455
private const val CLEAN_WITH_CREDENTIALS = 0xc2
private const val RETAINED_QOS1_WILL = 0x2c

sealed interface MqttPacket {
    class Connect(
        val clientId: String,
        val username: String,
        val password: String,
        val keepAliveSecs: Int,
        val willTopic: String? = null,
        val willPayload: ByteArray? = null,
    ) : MqttPacket {
        init {
            require(keepAliveSecs in 0..65535)
            require((willTopic == null) == (willPayload == null))
            if (willTopic != null) requireTopic(willTopic)
        }
    }

    data class ConnAck(val returnCode: Int) : MqttPacket {
        init {
            require(returnCode in 0..5) { "Invalid CONNACK code" }
        }

        val isPermanentAuthOrQuotaFailure get() = returnCode == 4 || returnCode == 5
    }

    /** A packet identifier is present exactly for QoS 1. */
    class Publish(
        val topic: String,
        val payload: ByteArray,
        val retained: Boolean = false,
        val packetId: Int? = null,
        val dup: Boolean = false,
    ) : MqttPacket {
        val qos get() = if (packetId == null) 0 else 1

        init {
            requireTopic(topic)
            require(!dup || packetId != null) { "DUP on QoS 0 PUBLISH" }
        }
    }

    data class PubAck(val packetId: Int) : MqttPacket
    data class Subscribe(val packetId: Int, val filters: List<String>) : MqttPacket {
        init {
            requireFilters(filters)
        }
    }

    data class SubAck(val packetId: Int, val returnCodes: List<Int>) : MqttPacket {
        init {
            require(returnCodes.isNotEmpty() && returnCodes.all { it in 0..2 || it == 0x80 }) { "Invalid SUBACK" }
        }
    }

    data class Unsubscribe(val packetId: Int, val filters: List<String>) : MqttPacket {
        init {
            requireFilters(filters)
        }
    }

    data class UnsubAck(val packetId: Int) : MqttPacket
    data object PingReq : MqttPacket
    data object PingResp : MqttPacket
    data object Disconnect : MqttPacket
}

private fun requireTopic(topic: String) {
    require(topic.isNotEmpty() && '+' !in topic && '#' !in topic) { "Invalid publish topic" }
}

private fun requireFilters(filters: List<String>) {
    require(filters.isNotEmpty()) { "Empty subscription" }
    for (filter in filters) {
        require(filter.isNotEmpty())
        val levels = filter.split('/')
        levels.forEachIndexed { index, level ->
            require('+' !in level || level == "+") { "Invalid single-level wildcard" }
            require('#' !in level || (level == "#" && index == levels.lastIndex)) { "Invalid multi-level wildcard" }
        }
    }
}

/** MQTT 3.1.1 with clean sessions, QoS 1 subscriptions and optional retained QoS 1 wills. */
object MqttPackets {
    fun encodeRemainingLength(length: Int): ByteArray {
        require(length in 0..MAX_REMAINING_LENGTH)
        val bytes = Buffer()
        var n = length
        do {
            val digit = n and 0x7f
            n = n ushr 7
            bytes.writeByte(if (n == 0) digit else digit or 0x80)
        } while (n != 0)
        return bytes.readByteArray()
    }

    internal fun readRemainingLength(source: BufferedSource): Int {
        var length = 0
        repeat(4) { index ->
            val digit = source.u8()
            length = length or ((digit and 0x7f) shl (7 * index))
            if (digit < 0x80) {
                require(index == 0 || digit != 0) { "Noncanonical remaining length" }
                return length
            }
        }
        throw IllegalArgumentException("Malformed remaining length")
    }

    fun encode(packet: MqttPacket): ByteArray {
        val body = Buffer()
        val header = with(body) {
            when (packet) {
                is MqttPacket.Connect -> {
                    string("MQTT")
                    writeByte(4)
                    val will = if (packet.willTopic == null) 0 else RETAINED_QOS1_WILL
                    writeByte(CLEAN_WITH_CREDENTIALS or will)
                    writeShort(packet.keepAliveSecs)
                    string(packet.clientId)
                    if (packet.willTopic != null) {
                        string(packet.willTopic)
                        binary(requireNotNull(packet.willPayload))
                    }
                    string(packet.username)
                    string(packet.password)
                    0x10
                }
                is MqttPacket.ConnAck -> {
                    writeByte(0).writeByte(packet.returnCode)
                    0x20
                }
                is MqttPacket.Publish -> {
                    string(packet.topic)
                    packet.packetId?.let { id(it) }
                    require(size + packet.payload.size <= MAX_MQTT_PACKET_BYTES) { "PUBLISH too large" }
                    write(packet.payload)
                    val flags = (if (packet.dup) 8 else 0) or (if (packet.retained) 1 else 0)
                    0x30 or (packet.qos shl 1) or flags
                }
                is MqttPacket.PubAck -> {
                    id(packet.packetId)
                    0x40
                }
                is MqttPacket.Subscribe -> {
                    id(packet.packetId)
                    for (filter in packet.filters) {
                        string(filter)
                        writeByte(1)
                    }
                    0x82
                }
                is MqttPacket.SubAck -> {
                    id(packet.packetId)
                    for (code in packet.returnCodes) writeByte(code)
                    0x90
                }
                is MqttPacket.Unsubscribe -> {
                    id(packet.packetId)
                    for (filter in packet.filters) string(filter)
                    0xa2
                }
                is MqttPacket.UnsubAck -> {
                    id(packet.packetId)
                    0xb0
                }
                MqttPacket.PingReq -> 0xc0
                MqttPacket.PingResp -> 0xd0
                MqttPacket.Disconnect -> 0xe0
            }
        }
        val length = encodeRemainingLength(body.size.toInt())
        require(1 + length.size + body.size <= MAX_MQTT_PACKET_BYTES) { "MQTT packet too large" }
        val frame = Buffer().writeByte(header).write(length)
        frame.write(body, body.size)
        return frame.readByteArray()
    }

    fun decode(bytes: ByteArray): MqttPacket {
        val source = Buffer().write(bytes)
        val packet = read(source)
        require(source.exhausted()) { "Trailing MQTT data" }
        return packet
    }

    /** Consume one packet, independent of TCP reads or WebSocket message boundaries. */
    fun read(source: BufferedSource): MqttPacket = try {
        val header = source.u8()
        val length = readRemainingLength(source)
        val headerSize = when {
            length < 128 -> 2
            length < 16384 -> 3
            length < 2097152 -> 4
            else -> 5
        }
        require(headerSize + length <= MAX_MQTT_PACKET_BYTES) { "MQTT packet too large" }
        val body = Buffer()
        source.readFully(body, length.toLong())
        val packet = body.packet(header)
        require(body.exhausted()) { "Trailing MQTT packet bytes" }
        packet
    } catch (e: EOFException) {
        throw IllegalArgumentException("Truncated MQTT packet", e)
    }

    private fun Buffer.packet(header: Int): MqttPacket = when (header) {
        0x10 -> {
            require(string() == "MQTT" && u8() == 4) { "Expected MQTT 3.1.1" }
            val flags = u8()
            require(flags == CLEAN_WITH_CREDENTIALS || flags == (CLEAN_WITH_CREDENTIALS or RETAINED_QOS1_WILL)) {
                "Invalid CONNECT flags"
            }
            val keepAliveSecs = u16()
            val clientId = string()
            val topic = if (flags and RETAINED_QOS1_WILL != 0) string() else null
            val payload = if (topic != null) binary() else null
            MqttPacket.Connect(clientId, string(), string(), keepAliveSecs, topic, payload)
        }
        0x20 -> {
            require(u8() == 0) { "Unexpected CONNACK session flags" }
            MqttPacket.ConnAck(u8())
        }
        in 0x30..0x3f -> {
            val qos = (header ushr 1) and 3
            require(qos <= 1) { "Unsupported PUBLISH QoS" }
            val topic = string()
            val id = if (qos == 1) id() else null
            MqttPacket.Publish(topic, readByteArray(), header and 1 != 0, id, header and 8 != 0)
        }
        0x40 -> MqttPacket.PubAck(id())
        0x82 -> MqttPacket.Subscribe(id(), buildList {
            while (!exhausted()) {
                add(string())
                require(u8() == 1) { "Expected QoS 1 subscription" }
            }
        })
        0x90 -> MqttPacket.SubAck(id(), buildList { while (!exhausted()) add(u8()) })
        0xa2 -> MqttPacket.Unsubscribe(id(), buildList { while (!exhausted()) add(string()) })
        0xb0 -> MqttPacket.UnsubAck(id())
        0xc0 -> MqttPacket.PingReq
        0xd0 -> MqttPacket.PingResp
        0xe0 -> MqttPacket.Disconnect
        else -> throw IllegalArgumentException("Invalid MQTT header")
    }

    private fun BufferedSource.u8() = readByte().toInt() and 0xff
    private fun Buffer.u16() = readShort().toInt() and 0xffff
    private fun Buffer.id() = u16().also { require(it != 0) { "Zero packet ID" } }
    private fun Buffer.id(value: Int) {
        require(value in 1..65535) { "Invalid packet ID" }
        writeShort(value)
    }

    private fun Buffer.binary() = readByteArray(u16().toLong())
    private fun Buffer.binary(bytes: ByteArray) {
        require(bytes.size <= 65535) { "MQTT field too long" }
        writeShort(bytes.size).write(bytes)
    }

    private fun Buffer.string() = utf8 { binary().decodeToString(throwOnInvalidSequence = true) }
        .also { require('\u0000' !in it) { "NUL in MQTT string" } }

    private fun Buffer.string(text: String) {
        require('\u0000' !in text) { "NUL in MQTT string" }
        binary(utf8 { text.encodeToByteArray(throwOnInvalidSequence = true) })
    }

    private inline fun <T> utf8(convert: () -> T): T = try {
        convert()
    } catch (e: CharacterCodingException) {
        throw IllegalArgumentException("Invalid MQTT UTF-8", e)
    }
}
