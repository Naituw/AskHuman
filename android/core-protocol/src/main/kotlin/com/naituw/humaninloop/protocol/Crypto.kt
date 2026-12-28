package com.naituw.humaninloop.protocol

import org.bouncycastle.crypto.InvalidCipherTextException
import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.generators.HKDFBytesGenerator
import org.bouncycastle.crypto.macs.HMac
import org.bouncycastle.crypto.modes.ChaCha20Poly1305
import org.bouncycastle.crypto.params.AEADParameters
import org.bouncycastle.crypto.params.HKDFParameters
import org.bouncycastle.crypto.params.KeyParameter
import org.bouncycastle.crypto.params.X25519PrivateKeyParameters
import org.bouncycastle.crypto.params.X25519PublicKeyParameters
import org.bouncycastle.util.encoders.Hex
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.util.zip.DataFormatException
import java.util.zip.Deflater
import java.util.zip.DeflaterOutputStream
import java.util.zip.Inflater

const val KEY_BYTES = 32
const val NONCE_BYTES = 12
const val TAG_BYTES = 16

class X25519KeyPair(secret: ByteArray = randomBytes(KEY_BYTES)) {
    private val privateKey = X25519PrivateKeyParameters(secret)
    val publicKey: ByteArray = privateKey.generatePublicKey().encoded

    fun sharedSecret(peerPublic: ByteArray): ByteArray {
        val peer = X25519PublicKeyParameters(peerPublic)
        val shared = ByteArray(KEY_BYTES)
        try {
            // Bouncy Castle rejects a non-contributory (all-zero) agreement.
            privateKey.generateSecret(peer, shared, 0)
        } catch (e: IllegalStateException) {
            throw IllegalArgumentException("Non-contributory X25519 public key", e)
        }
        return shared
    }
}

class PairKeys(val m2p: ByteArray, val p2m: ByteArray, val sas: ByteArray)

private fun hkdf(ikm: ByteArray, salt: ByteArray, info: ByteArray, size: Int): ByteArray {
    val generator = HKDFBytesGenerator(SHA256Digest())
    generator.init(HKDFParameters(ikm, salt, info))
    return ByteArray(size).also { generator.generateBytes(it, 0, size) }
}

fun ticketKey(ticketSecret: ByteArray, ticketId: String): ByteArray {
    require(ticketSecret.size == KEY_BYTES)
    return hkdf(ticketSecret, "ah1-ticket".encodeToByteArray(), ticketId.encodeToByteArray(), KEY_BYTES)
}

fun derivePairKeys(
    sharedSecret: ByteArray,
    ticketSecret: ByteArray,
    macId: String,
    phoneId: String,
    ticketId: String,
    macPubKey: ByteArray,
    phonePubKey: ByteArray,
): PairKeys {
    require(sharedSecret.size == KEY_BYTES && ticketSecret.size == KEY_BYTES)
    require(macPubKey.size == KEY_BYTES && phonePubKey.size == KEY_BYTES)
    val prefix = "ah1-pair\u0000$macId\u0000$phoneId\u0000$ticketId\u0000"
    val info = prefix.encodeToByteArray() + macPubKey + phonePubKey
    val keys = hkdf(sharedSecret, ticketSecret, info, 3 * KEY_BYTES)
    return PairKeys(keys.copyOfRange(0, 32), keys.copyOfRange(32, 64), keys.copyOfRange(64, 96))
}

fun sasCode(sas: ByteArray): String {
    val hmac = HMac(SHA256Digest())
    hmac.init(KeyParameter(sas))
    val data = "ah1-sas".encodeToByteArray()
    hmac.update(data, 0, data.size)
    val tag = ByteArray(hmac.macSize)
    hmac.doFinal(tag, 0)
    return (ByteBuffer.wrap(tag).int.toUInt() % 1_000_000u).toString().padStart(6, '0')
}

class AuthenticationException internal constructor(cause: Throwable) :
    IllegalArgumentException("Envelope authentication failed", cause)

fun aeadSeal(key: ByteArray, nonce: ByteArray, aad: ByteArray, plaintext: ByteArray): ByteArray =
    aead(true, key, nonce, aad, plaintext)

fun aeadOpen(key: ByteArray, nonce: ByteArray, aad: ByteArray, ciphertext: ByteArray): ByteArray =
    aead(false, key, nonce, aad, ciphertext)

private fun aead(encrypt: Boolean, key: ByteArray, nonce: ByteArray, aad: ByteArray, input: ByteArray): ByteArray {
    val cipher = ChaCha20Poly1305()
    cipher.init(encrypt, AEADParameters(KeyParameter(key), TAG_BYTES * 8, nonce, aad))
    val output = ByteArray(cipher.getOutputSize(input.size))
    val offset = cipher.processBytes(input, 0, input.size, output, 0)
    try {
        cipher.doFinal(output, offset)
    } catch (e: InvalidCipherTextException) {
        throw AuthenticationException(e)
    }
    return output
}

fun rawDeflate(bytes: ByteArray): ByteArray {
    val deflater = Deflater(Deflater.DEFAULT_COMPRESSION, true)
    try {
        val output = ByteArrayOutputStream()
        DeflaterOutputStream(output, deflater).use { it.write(bytes) }
        return output.toByteArray()
    } finally {
        deflater.end()
    }
}

fun rawInflate(bytes: ByteArray, maxBytes: Int = MAX_PLAINTEXT_BYTES): ByteArray {
    val inflater = Inflater(true)
    try {
        inflater.setInput(bytes)
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        while (!inflater.finished()) {
            // Read at most one byte past the limit, even for highly compressible input.
            val remaining = maxBytes - output.size()
            val count = inflater.inflate(buffer, 0, minOf(buffer.size, remaining + 1))
            require(count <= remaining) { "Inflated plaintext too large" }
            require(count > 0 || inflater.finished()) { "Truncated DEFLATE stream" }
            output.write(buffer, 0, count)
        }
        return output.toByteArray()
    } catch (e: DataFormatException) {
        throw IllegalArgumentException("Malformed DEFLATE stream", e)
    } finally {
        inflater.end()
    }
}

fun sha256Bytes(bytes: ByteArray, offset: Int = 0, length: Int = bytes.size - offset): ByteArray {
    val digest = SHA256Digest()
    digest.update(bytes, offset, length)
    val output = ByteArray(digest.digestSize)
    digest.doFinal(output, 0)
    return output
}

fun sha256Hex(bytes: ByteArray): String = Hex.toHexString(sha256Bytes(bytes))
