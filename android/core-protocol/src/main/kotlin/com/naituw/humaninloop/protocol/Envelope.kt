package com.naituw.humaninloop.protocol

import kotlinx.serialization.Required
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import java.nio.ByteBuffer

const val BINARY_MAGIC: Byte = 0xA1.toByte()
const val BLOB_MARKER: Byte = 0x01
private const val BINARY_HEADER_BYTES = 1 + 1 + 2 + 16 + NONCE_BYTES

enum class WireFormat { JSON, BINARY }

@Serializable
data class Envelope(
    @Required val v: Int = PROTO_VERSION,
    val f: String,
    val k: Int,
    val n: String,
    val c: String,
    val z: Int? = null,
)

/** Parsed routing fields are unauthenticated until the frame has been opened. */
class EnvelopeFrame internal constructor(
    val sender: String,
    val kid: Int,
    val nonce: ByteArray,
    val ciphertext: ByteArray,
    val compressed: Boolean,
    val binary: Boolean,
) {
    fun encodeJson(): ByteArray {
        val env = Envelope(
            f = sender,
            k = kid,
            n = encodeBase64Url(nonce),
            c = encodeBase64Url(ciphertext),
            z = if (compressed) 1 else null,
        )
        return WireCodec.json.encodeToString(env).encodeToByteArray().also { require(it.size <= MAX_ENVELOPE_BYTES) }
    }

    /** Returns null if the sender or key ID cannot be represented in a binary header. */
    fun encodeBinary(): ByteArray? {
        if (kid !in 0..65535 || sender.length != 26) return null
        val senderBytes = try {
            decodeBase32(sender)
        } catch (_: IllegalArgumentException) {
            return null
        }
        return ByteBuffer.allocate(BINARY_HEADER_BYTES + ciphertext.size)
            .put(BINARY_MAGIC)
            .put(if (compressed) 1.toByte() else 0.toByte())
            .putShort(kid.toShort())
            .put(senderBytes)
            .put(nonce)
            .put(ciphertext)
            .array()
    }
}

fun mqttAad(topic: String, senderId: String, kid: Int, compressed: Boolean = false): ByteArray {
    val marker = if (compressed) "|z1" else ""
    return "ah1|$topic|$senderId|$kid$marker".encodeToByteArray()
}

fun pushAad(senderId: String, kid: Int): ByteArray = "ah1|push|$senderId|$kid".encodeToByteArray()

fun parseFrame(bytes: ByteArray): EnvelopeFrame {
    require(bytes.size <= MAX_ENVELOPE_BYTES) { "Envelope too large" }
    if (bytes.firstOrNull() != BINARY_MAGIC) return parseJson(bytes, push = false)
    require(bytes.size >= BINARY_HEADER_BYTES + TAG_BYTES) { "Truncated binary envelope" }
    val flags = bytes[1].toInt()
    require(flags in 0..1) { "Reserved envelope flags" }
    return EnvelopeFrame(
        sender = encodeBase32(bytes.copyOfRange(4, 20)),
        kid = ByteBuffer.wrap(bytes).getShort(2).toInt() and 0xffff,
        nonce = bytes.copyOfRange(20, BINARY_HEADER_BYTES),
        ciphertext = bytes.copyOfRange(BINARY_HEADER_BYTES, bytes.size),
        compressed = flags == 1,
        binary = true,
    )
}

/** The relay may strip v from a push. MQTT envelopes always carry it. */
fun parsePushFrame(bytes: ByteArray): EnvelopeFrame {
    require(bytes.size <= MAX_ENVELOPE_BYTES) { "Envelope too large" }
    return parseJson(bytes, push = true)
}

private fun parseJson(bytes: ByteArray, push: Boolean): EnvelopeFrame {
    val fields = WireCodec.json.parseToJsonElement(bytes.utf8()).jsonObject
    val version = fields["v"]
    require(version == JsonPrimitive(PROTO_VERSION) || (push && version == null)) { "Unsupported envelope version" }
    val marker = fields["z"]
    require(marker == null || (!push && marker == JsonPrimitive(1))) { "Invalid compression marker" }
    val kid = fields["k"]?.toString()?.toIntOrNull()
    require(kid != null && kid >= 0) { "Invalid key ID" }
    fun string(key: String): String {
        val field = fields[key]
        require(field is JsonPrimitive && field.isString) { "Invalid envelope field $key" }
        return field.content
    }
    val nonce = decodeBase64Url(string("n"))
    val ciphertext = decodeBase64Url(string("c"))
    require(nonce.size == NONCE_BYTES && ciphertext.size >= TAG_BYTES) { "Invalid nonce or ciphertext size" }
    return EnvelopeFrame(string("f"), kid, nonce, ciphertext, marker != null, binary = false)
}

/** Binary is negotiated per peer. Send JSON if its routing fields do not fit a binary header. */
fun sealEnvelope(
    key: ByteArray,
    topic: String,
    senderId: String,
    kid: Int,
    plaintext: ByteArray,
    format: WireFormat = WireFormat.JSON,
    compressed: Boolean = false,
    nonce: ByteArray = randomBytes(NONCE_BYTES),
): ByteArray {
    require(kid >= 0 && plaintext.size <= MAX_PLAINTEXT_BYTES)
    require(!compressed || plaintext.firstOrNull() != BLOB_MARKER) { "A blob cannot be compressed" }
    val data = if (compressed) rawDeflate(plaintext) else plaintext
    val ciphertext = aeadSeal(key, nonce, mqttAad(topic, senderId, kid, compressed), data)
    val frame = EnvelopeFrame(senderId, kid, nonce, ciphertext, compressed, binary = false)
    if (format == WireFormat.BINARY) frame.encodeBinary()?.let { return it }
    return frame.encodeJson()
}

fun openEnvelope(key: ByteArray, topic: String, bytes: ByteArray): ByteArray =
    openEnvelope(key, topic, parseFrame(bytes))

fun openEnvelope(key: ByteArray, topic: String, frame: EnvelopeFrame): ByteArray {
    val aad = mqttAad(topic, frame.sender, frame.kid, frame.compressed)
    val plaintext = aeadOpen(key, frame.nonce, aad, frame.ciphertext)
    if (frame.compressed) return rawInflate(plaintext)
    require(plaintext.size <= MAX_PLAINTEXT_BYTES) { "Plaintext too large" }
    return plaintext
}

fun sealMessage(
    key: ByteArray,
    topic: String,
    senderId: String,
    kid: Int,
    message: PlainMessage<JsonElement>,
    format: WireFormat = WireFormat.JSON,
): ByteArray = sealEnvelope(key, topic, senderId, kid, WireCodec.json.encodeToString(message).encodeToByteArray(), format)

sealed interface OpenedMessage {
    val head: PlainMessage<JsonElement>

    data class Message(override val head: PlainMessage<JsonElement>) : OpenedMessage
    class Blob(override val head: PlainMessage<JsonElement>, val bytes: ByteArray) : OpenedMessage
}

fun openMessage(key: ByteArray, topic: String, bytes: ByteArray): OpenedMessage =
    openMessage(key, topic, parseFrame(bytes))

fun openMessage(key: ByteArray, topic: String, frame: EnvelopeFrame): OpenedMessage {
    val plaintext = openEnvelope(key, topic, frame)
    if (plaintext.firstOrNull() == BLOB_MARKER) {
        require(!frame.compressed) { "Compressed blob" }
        return decodeBlob(plaintext)
    }
    return OpenedMessage.Message(WireCodec.json.decodeFromString(plaintext.utf8()))
}

fun encodeBlob(head: PlainMessage<JsonElement>, bytes: ByteArray): ByteArray {
    val header = WireCodec.json.encodeToString(head).encodeToByteArray()
    require(header.size <= MAX_BLOB_HEADER_BYTES && bytes.size <= ASSET_CHUNK_BYTES) { "Blob too large" }
    return ByteBuffer.allocate(5 + header.size + bytes.size)
        .put(BLOB_MARKER)
        .putInt(header.size)
        .put(header)
        .put(bytes)
        .array()
}

fun decodeBlob(plaintext: ByteArray): OpenedMessage.Blob {
    require(plaintext.size in 5..MAX_PLAINTEXT_BYTES && plaintext[0] == BLOB_MARKER) { "Invalid blob" }
    val size = ByteBuffer.wrap(plaintext).getInt(1)
    require(size in 0..MAX_BLOB_HEADER_BYTES && plaintext.size - 5 - size in 0..ASSET_CHUNK_BYTES) {
        "Invalid blob length"
    }
    val header = plaintext.copyOfRange(5, 5 + size).utf8()
    return OpenedMessage.Blob(
        WireCodec.json.decodeFromString(header),
        plaintext.copyOfRange(5 + size, plaintext.size),
    )
}

fun sealBlob(
    key: ByteArray,
    topic: String,
    senderId: String,
    kid: Int,
    head: PlainMessage<JsonElement>,
    bytes: ByteArray,
    nonce: ByteArray = randomBytes(NONCE_BYTES),
): ByteArray {
    val data = encodeBlob(head, bytes)
    val ciphertext = aeadSeal(key, nonce, mqttAad(topic, senderId, kid), data)
    val frame = EnvelopeFrame(senderId, kid, nonce, ciphertext, compressed = false, binary = false)
    return requireNotNull(frame.encodeBinary()) { "Blob requires a binary envelope" }
}

fun openBlob(key: ByteArray, topic: String, bytes: ByteArray): OpenedMessage.Blob =
    requireNotNull(openMessage(key, topic, bytes) as? OpenedMessage.Blob) { "Expected blob" }

fun sealPushEnvelope(
    key: ByteArray,
    senderId: String,
    kid: Int,
    plaintext: ByteArray,
    nonce: ByteArray = randomBytes(NONCE_BYTES),
): ByteArray {
    require(kid >= 0 && plaintext.size <= MAX_PLAINTEXT_BYTES)
    require(plaintext.firstOrNull() != BLOB_MARKER) { "A push cannot carry a blob" }
    val ciphertext = aeadSeal(key, nonce, pushAad(senderId, kid), plaintext)
    return EnvelopeFrame(senderId, kid, nonce, ciphertext, compressed = false, binary = false).encodeJson()
}

fun openPushEnvelope(key: ByteArray, bytes: ByteArray): ByteArray = openPushEnvelope(key, parsePushFrame(bytes))

fun openPushEnvelope(key: ByteArray, frame: EnvelopeFrame): ByteArray {
    require(!frame.binary && !frame.compressed) { "A push requires an uncompressed JSON envelope" }
    val plaintext = aeadOpen(key, frame.nonce, pushAad(frame.sender, frame.kid), frame.ciphertext)
    require(plaintext.size <= MAX_PLAINTEXT_BYTES && plaintext.firstOrNull() != BLOB_MARKER) { "Invalid push" }
    return plaintext
}

fun sealPush(key: ByteArray, senderId: String, kid: Int, payload: PushPlain): ByteArray =
    sealPushEnvelope(key, senderId, kid, WireCodec.json.encodeToString(payload).encodeToByteArray())

fun openPush(key: ByteArray, frame: EnvelopeFrame): PushPlain =
    WireCodec.json.decodeFromString(openPushEnvelope(key, frame).utf8())

fun openPush(key: ByteArray, bytes: ByteArray): PushPlain = openPush(key, parsePushFrame(bytes))
