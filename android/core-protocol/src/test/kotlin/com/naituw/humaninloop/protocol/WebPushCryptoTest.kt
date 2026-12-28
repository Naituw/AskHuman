package com.naituw.humaninloop.protocol

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class WebPushCryptoTest {
    @Test
    fun decryptsOfficialRfc8291AppendixATestVector() {
        val uaPrivateRaw = decodeBase64Url("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94")
        val uaPublic = decodeBase64Url(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        )
        val authSecret = decodeBase64Url("BTBZMqHH6r4Tts7J_aSIgg")
        val body = decodeBase64Url(
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
        )

        val decrypted = WebPushCrypto.decryptWithRawScalar(uaPrivateRaw, uaPublic, authSecret, body)
        assertNotNull(decrypted)
        assertArrayEquals("When I grow up, I want to be a watermelon".encodeToByteArray(), decrypted)
    }

    @Test
    fun generatesKeysAndRoundTripsEncryptedAskHumanPayload() {
        val keys = WebPushCrypto.generateKeys()
        val payload = """{"ah":{"v":1,"f":"mac","k":1,"n":"nonce","c":"cipher"},"collapseId":"rq-1"}"""
            .encodeToByteArray()

        val encrypted = WebPushCrypto.encryptAes128Gcm(keys.p256dh, keys.auth, payload)
        val decrypted = WebPushCrypto.decryptAes128Gcm(keys.privateKeyPkcs8, keys.p256dh, keys.auth, encrypted)
        assertNotNull(decrypted)
        assertArrayEquals(payload, decrypted)

        // Tampering with ciphertext or auth secret must fail authentication.
        val tampered = encrypted.copyOf().also { it[it.lastIndex] = (it[it.lastIndex].toInt() xor 0x01).toByte() }
        assertNull(WebPushCrypto.decryptAes128Gcm(keys.privateKeyPkcs8, keys.p256dh, keys.auth, tampered))
        assertNull(WebPushCrypto.decryptAes128Gcm(keys.privateKeyPkcs8, keys.p256dh, encodeBase64Url(ByteArray(16)), encrypted))
    }

    @Test
    fun endpointValidationMatchesMacSsrfPolicy() {
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("https://ntfy.example.com/up_topic"))
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("https://updates.push.services.mozilla.com/wpush/v2/tok"))
        val lanHost = listOf(192, 168, 1, 50).joinToString(".")
        val tailnetHost = listOf(100, 100, 10, 2).joinToString(".")
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("http://$lanHost:8080/up_topic"))
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("http://$tailnetHost:2586/up_topic"))
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("http://nas.local:8080/up_topic"))
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("http://ntfy.demo.ts.net/up_topic"))
        assertTrue(WebPushCrypto.isValidUnifiedPushEndpoint("http://[fd7a:115c:a1e0::1]:8080/up_topic"))

        for (bad in listOf(
            "",
            "ftp://ntfy.example.com/up",
            "http://ntfy.example.com/up",
            "http://198.51.100.10/up",
            "https://localhost/up",
            "http://127.0.0.1:8080/up",
            "https://127.0.0.1/up",
            "https://[::1]/up",
            "http://169.254.169.254/latest/meta-data/",
            "https://169.254.169.254/up",
            "https://user:pass@ntfy.example.com/up",
        )) {
            assertFalse(WebPushCrypto.isValidUnifiedPushEndpoint(bad), "expected rejection for $bad")
        }
    }
}
