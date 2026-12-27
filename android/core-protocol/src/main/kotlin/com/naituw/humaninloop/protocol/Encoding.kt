package com.naituw.humaninloop.protocol

import java.nio.charset.CharacterCodingException
import java.security.SecureRandom
import java.util.Base64

private const val BASE32 = "abcdefghijklmnopqrstuvwxyz234567"
private val random = SecureRandom()

internal fun randomBytes(size: Int) = ByteArray(size).also(random::nextBytes)

internal fun ByteArray.utf8(): String = try {
    decodeToString(throwOnInvalidSequence = true)
} catch (e: CharacterCodingException) {
    throw IllegalArgumentException("Invalid UTF-8", e)
}

fun encodeBase32(bytes: ByteArray): String = buildString((bytes.size * 8 + 4) / 5) {
    var acc = 0
    var bits = 0
    for (byte in bytes) {
        acc = (acc shl 8) or (byte.toInt() and 255)
        bits += 8
        while (bits >= 5) {
            bits -= 5
            append(BASE32[(acc ushr bits) and 31])
        }
    }
    if (bits > 0) append(BASE32[(acc shl (5 - bits)) and 31])
}

fun decodeBase32(text: String): ByteArray {
    val bytes = ByteArray(text.length * 5 / 8)
    var offset = 0
    var acc = 0
    var bits = 0
    for (char in text) {
        val value = BASE32.indexOf(char)
        require(value >= 0) { "Invalid lowercase base32" }
        acc = (acc shl 5) or value
        bits += 5
        if (bits >= 8) {
            bits -= 8
            bytes[offset++] = (acc ushr bits).toByte()
            acc = acc and ((1 shl bits) - 1)
        }
    }
    require(bits < 5 && acc == 0) { "Noncanonical base32 tail" }
    return bytes
}

fun encodeBase64Url(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)

fun decodeBase64Url(text: String): ByteArray {
    require('=' !in text) { "Padded base64url" }
    val bytes = Base64.getUrlDecoder().decode(text)
    // The JDK decoder ignores unused bits in the last character.
    val tail = bytes.size % 3
    if (tail != 0) {
        require(text.last() == encodeBase64Url(bytes.copyOfRange(bytes.size - tail, bytes.size)).last()) {
            "Noncanonical base64url tail"
        }
    }
    return bytes
}

fun isValidId(id: String): Boolean = id.length == 26 && id.all { it in BASE32 }

fun randomDeviceId(): String = encodeBase32(randomBytes(16))
fun randomTicketId(): String = encodeBase32(randomBytes(16))
fun randomMsgId(): String = encodeBase64Url(randomBytes(16))
fun randomEventId(): String = encodeBase64Url(randomBytes(16))
