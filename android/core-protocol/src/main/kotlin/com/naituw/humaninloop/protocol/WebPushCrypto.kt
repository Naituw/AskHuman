package com.naituw.humaninloop.protocol

import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.generators.HKDFBytesGenerator
import org.bouncycastle.crypto.params.HKDFParameters
import java.math.BigInteger
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.URI
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.PublicKey
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPrivateKeySpec
import java.security.spec.ECPublicKeySpec
import java.security.spec.PKCS8EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * RFC 8291 / RFC 8188 (`aes128gcm`) Web Push decryption and P-256 subscription key generation
 * for UnifiedPush endpoints, plus URL validation matching the Mac gateway SSRF policy.
 */
object WebPushCrypto {
    private const val P256_COORD_LEN = 32
    private const val P256_UNCOMPRESSED_LEN = 65
    private const val AUTH_SECRET_LEN = 16
    private const val SALT_LEN = 16
    private const val HEADER_LEN = SALT_LEN + 4 + 1 + P256_UNCOMPRESSED_LEN // 86 bytes
    private const val CEK_LEN = 16
    private const val NONCE_LEN = 12
    private const val GCM_TAG_BITS = 128
    private const val GCM_TAG_BYTES = 16
    private const val RECORD_SIZE = 4096

    data class KeyMaterial(
        val privateKeyPkcs8: String,
        val p256dh: String,
        val auth: String,
    )

    private val p256Spec: ECParameterSpec by lazy {
        val params = AlgorithmParameters.getInstance("EC")
        params.init(ECGenParameterSpec("secp256r1"))
        params.getParameterSpec(ECParameterSpec::class.java)
    }

    /** Generates a fresh P-256 subscription key pair and 16-byte authentication secret. */
    fun generateKeys(): KeyMaterial {
        val generator = KeyPairGenerator.getInstance("EC")
        generator.initialize(ECGenParameterSpec("secp256r1"))
        val pair = generator.generateKeyPair()
        val pub = pair.public as ECPublicKey
        val uncompressed = encodeUncompressedPoint(pub.w)
        val auth = randomBytes(AUTH_SECRET_LEN)
        return KeyMaterial(
            privateKeyPkcs8 = encodeBase64Url(pair.private.encoded),
            p256dh = encodeBase64Url(uncompressed),
            auth = encodeBase64Url(auth),
        )
    }

    /**
     * Decrypts a single-record RFC 8291 `aes128gcm` Web Push payload using the stored subscription keys.
     * Returns null on malformed framing, invalid curve points, or authentication tag mismatch.
     */
    fun decryptAes128Gcm(
        privateKeyPkcs8: String,
        p256dh: String,
        auth: String,
        body: ByteArray,
    ): ByteArray? = runCatching {
        val privateBytes = decodeBase64Url(privateKeyPkcs8)
        val privateKey = KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(privateBytes))
        decryptWithPrivateKey(privateKey, decodeBase64Url(p256dh), decodeBase64Url(auth), body)
    }.getOrNull()

    /** Test/vector helper accepting a raw 32-byte big-endian P-256 private scalar (as in RFC 8291 §5). */
    internal fun decryptWithRawScalar(
        rawScalar: ByteArray,
        uaPublic: ByteArray,
        authSecret: ByteArray,
        body: ByteArray,
    ): ByteArray? = runCatching {
        val privateKey = KeyFactory.getInstance("EC")
            .generatePrivate(ECPrivateKeySpec(BigInteger(1, rawScalar), p256Spec))
        decryptWithPrivateKey(privateKey, uaPublic, authSecret, body)
    }.getOrNull()

    /** Test helper encrypting a single-record RFC 8291 `aes128gcm` message for round-trip tests. */
    internal fun encryptAes128Gcm(
        uaPublicB64: String,
        authB64: String,
        plaintext: ByteArray,
    ): ByteArray {
        val uaPublic = decodeBase64Url(uaPublicB64)
        val authSecret = decodeBase64Url(authB64)
        require(uaPublic.size == P256_UNCOMPRESSED_LEN && uaPublic[0] == 0x04.toByte())
        require(authSecret.size == AUTH_SECRET_LEN)
        val generator = KeyPairGenerator.getInstance("EC")
        generator.initialize(ECGenParameterSpec("secp256r1"))
        val ephemeral = generator.generateKeyPair()
        val asPublic = encodeUncompressedPoint((ephemeral.public as ECPublicKey).w)
        val salt = randomBytes(SALT_LEN)
        val peerPublic = decodeUncompressedPoint(uaPublic)
        val ecdhSecret = agreeP256(ephemeral.private, peerPublic)
        val (cek, nonce) = deriveKeyAndNonce(ecdhSecret, uaPublic, asPublic, authSecret, salt)
        val padded = plaintext + byteArrayOf(0x02)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(cek, "AES"), GCMParameterSpec(GCM_TAG_BITS, nonce))
        val ciphertext = cipher.doFinal(padded)
        val header = ByteArray(HEADER_LEN)
        System.arraycopy(salt, 0, header, 0, SALT_LEN)
        header[16] = ((RECORD_SIZE ushr 24) and 0xFF).toByte()
        header[17] = ((RECORD_SIZE ushr 16) and 0xFF).toByte()
        header[18] = ((RECORD_SIZE ushr 8) and 0xFF).toByte()
        header[19] = (RECORD_SIZE and 0xFF).toByte()
        header[20] = P256_UNCOMPRESSED_LEN.toByte()
        System.arraycopy(asPublic, 0, header, 21, P256_UNCOMPRESSED_LEN)
        return header + ciphertext
    }

    private fun decryptWithPrivateKey(
        privateKey: PrivateKey,
        uaPublic: ByteArray,
        authSecret: ByteArray,
        body: ByteArray,
    ): ByteArray {
        require(uaPublic.size == P256_UNCOMPRESSED_LEN && uaPublic[0] == 0x04.toByte()) { "Invalid uaPublic" }
        require(authSecret.size == AUTH_SECRET_LEN) { "Invalid auth secret" }
        require(body.size >= HEADER_LEN + 1 + GCM_TAG_BYTES) { "Truncated aes128gcm payload" }

        val salt = body.copyOfRange(0, SALT_LEN)
        val idLen = body[20].toInt() and 0xFF
        require(idLen == P256_UNCOMPRESSED_LEN) { "Unexpected keyid length: $idLen" }
        val asPublic = body.copyOfRange(21, HEADER_LEN)
        require(asPublic[0] == 0x04.toByte()) { "Invalid sender P-256 point" }
        val ciphertext = body.copyOfRange(HEADER_LEN, body.size)

        val senderKey = decodeUncompressedPoint(asPublic)
        val ecdhSecret = agreeP256(privateKey, senderKey)
        val (cek, nonce) = deriveKeyAndNonce(ecdhSecret, uaPublic, asPublic, authSecret, salt)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(cek, "AES"), GCMParameterSpec(GCM_TAG_BITS, nonce))
        val plainPadded = cipher.doFinal(ciphertext)

        var end = plainPadded.size - 1
        while (end >= 0 && plainPadded[end] == 0x00.toByte()) end--
        require(end >= 0 && plainPadded[end] == 0x02.toByte()) { "Missing RFC 8188 final record delimiter" }
        return plainPadded.copyOfRange(0, end)
    }

    private fun agreeP256(privateKey: PrivateKey, publicKey: PublicKey): ByteArray {
        val agreement = KeyAgreement.getInstance("ECDH")
        agreement.init(privateKey)
        agreement.doPhase(publicKey, true)
        val raw = agreement.generateSecret()
        return toFixedLengthUnsigned(raw, P256_COORD_LEN)
    }

    private fun deriveKeyAndNonce(
        ecdhSecret: ByteArray,
        uaPublic: ByteArray,
        asPublic: ByteArray,
        authSecret: ByteArray,
        salt: ByteArray,
    ): Pair<ByteArray, ByteArray> {
        val keyInfo = "WebPush: info\u0000".encodeToByteArray() + uaPublic + asPublic
        val ikm = hkdfSha256(ikm = ecdhSecret, salt = authSecret, info = keyInfo, size = 32)
        val cek = hkdfSha256(ikm = ikm, salt = salt, info = "Content-Encoding: aes128gcm\u0000".encodeToByteArray(), size = CEK_LEN)
        val nonce = hkdfSha256(ikm = ikm, salt = salt, info = "Content-Encoding: nonce\u0000".encodeToByteArray(), size = NONCE_LEN)
        return cek to nonce
    }

    private fun hkdfSha256(ikm: ByteArray, salt: ByteArray, info: ByteArray, size: Int): ByteArray {
        val gen = HKDFBytesGenerator(SHA256Digest())
        gen.init(HKDFParameters(ikm, salt, info))
        return ByteArray(size).also { gen.generateBytes(it, 0, size) }
    }

    private fun encodeUncompressedPoint(point: ECPoint): ByteArray {
        val x = toFixedLengthUnsigned(point.affineX.toByteArray(), P256_COORD_LEN)
        val y = toFixedLengthUnsigned(point.affineY.toByteArray(), P256_COORD_LEN)
        return ByteArray(P256_UNCOMPRESSED_LEN).apply {
            this[0] = 0x04
            System.arraycopy(x, 0, this, 1, P256_COORD_LEN)
            System.arraycopy(y, 0, this, 1 + P256_COORD_LEN, P256_COORD_LEN)
        }
    }

    private fun decodeUncompressedPoint(encoded: ByteArray): PublicKey {
        require(encoded.size == P256_UNCOMPRESSED_LEN && encoded[0] == 0x04.toByte())
        val x = BigInteger(1, encoded.copyOfRange(1, 1 + P256_COORD_LEN))
        val y = BigInteger(1, encoded.copyOfRange(1 + P256_COORD_LEN, P256_UNCOMPRESSED_LEN))
        return KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(ECPoint(x, y), p256Spec))
    }

    private fun toFixedLengthUnsigned(bytes: ByteArray, length: Int): ByteArray {
        var offset = 0
        while (offset < bytes.size - 1 && bytes[offset] == 0.toByte()) offset++
        val significant = bytes.size - offset
        require(significant <= length) { "Value exceeds $length bytes" }
        val out = ByteArray(length)
        System.arraycopy(bytes, offset, out, length - significant, significant)
        return out
    }

    /**
     * Validates a UnifiedPush endpoint URL against AskHuman's SSRF policy:
     * allows `https://` and private LAN/Tailnet `http://`; rejects loopback (`localhost`, `127/8`, `::1`),
     * link-local/metadata (`169.254/16`, `fe80::/10`), embedded credentials, and public plaintext `http://` literals.
     */
    fun isValidUnifiedPushEndpoint(raw: String, allowLoopback: Boolean = false): Boolean {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.length > 2048) return false
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return false
        val scheme = uri.scheme?.lowercase() ?: return false
        if (scheme != "https" && scheme != "http") return false
        if (uri.rawUserInfo != null) return false
        val host = uri.host?.trimEnd('.')?.lowercase()?.takeIf { it.isNotEmpty() } ?: return false
        if (!allowLoopback && (host == "localhost" || host.endsWith(".localhost"))) return false

        val isHttps = scheme == "https"
        val bare = host.removePrefix("[").removeSuffix("]")
        val literal = parseIpLiteral(bare)
        if (literal != null) {
            return isAllowedIpLiteral(literal, isHttps, allowLoopback)
        }
        // For plaintext http:// hostnames, allow local/Tailnet suffixes or bare single-label LAN hostnames;
        // the Mac gateway additionally enforces post-DNS IP checks on every connection.
        return isHttps || allowLoopback ||
            host.endsWith(".local") || host.endsWith(".lan") || host.endsWith(".home.arpa") ||
            host.endsWith(".internal") || host.endsWith(".ts.net") || '.' !in host
    }

    private fun parseIpLiteral(host: String): InetAddress? {
        val ipv4Like = host.all { it in '0'..'9' || it == '.' } && '.' in host
        val ipv6Like = ':' in host
        if (!ipv4Like && !ipv6Like) return null
        return runCatching { InetAddress.getByName(host) }.getOrNull()
    }

    private fun isAllowedIpLiteral(addr: InetAddress, isHttps: Boolean, allowLoopback: Boolean): Boolean {
        if (addr.isLoopbackAddress) return allowLoopback
        if (addr.isAnyLocalAddress || addr.isLinkLocalAddress || addr.isMulticastAddress) return false
        if (addr is Inet4Address && (addr.address[0].toInt() and 0xFF) == 0) return false
        if (isHttps) return true
        return when (addr) {
            is Inet4Address -> isPrivateLanOrTailnetV4(addr.address)
            is Inet6Address -> {
                val b = addr.address
                ((b[0].toInt() and 0xFE) == 0xFC) // Unique Local fc00::/7
            }
            else -> false
        }
    }

    private fun isPrivateLanOrTailnetV4(octets: ByteArray): Boolean {
        val a = octets[0].toInt() and 0xFF
        val b = octets[1].toInt() and 0xFF
        return a == 10 ||
            (a == 172 && b in 16..31) ||
            (a == 192 && b == 168) ||
            (a == 100 && b in 64..127)
    }
}
