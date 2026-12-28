package com.naituw.humaninloop.transport

import com.naituw.humaninloop.protocol.DirectOffer
import com.naituw.humaninloop.protocol.NONCE_BYTES
import com.naituw.humaninloop.protocol.TAG_BYTES
import com.naituw.humaninloop.protocol.aeadOpen
import com.naituw.humaninloop.protocol.aeadSeal
import com.naituw.humaninloop.protocol.encodeBase64Url
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket

class DirectClientTest {
    private fun ip(a: Int, b: Int, c: Int, d: Int) = "$a.$b.$c.$d"

    @Test
    fun directHostPolicyAllowsOnlyPrivateLocalAndTailnetAddresses() {
        assertTrue(isAllowedDirectHost(ip(10, 0, 0, 1)))
        assertTrue(isAllowedDirectHost(ip(172, 16, 0, 1)))
        assertTrue(isAllowedDirectHost(ip(172, 31, 255, 254)))
        assertTrue(isAllowedDirectHost(ip(192, 168, 1, 50)))
        assertTrue(isAllowedDirectHost(ip(169, 254, 1, 2)))
        assertTrue(isAllowedDirectHost(ip(100, 64, 0, 1)))
        assertTrue(isAllowedDirectHost(ip(100, 127, 255, 255)))
        assertTrue(isAllowedDirectHost("fc00::1"))
        assertTrue(isAllowedDirectHost("fd7a:115c:a1e0::1"))

        assertFalse(isAllowedDirectHost(ip(127, 0, 0, 1)))
        assertTrue(isAllowedDirectHost(ip(127, 0, 0, 1), allowLoopback = true))
        assertFalse(isAllowedDirectHost("::1"))
        assertTrue(isAllowedDirectHost("::1", allowLoopback = true))

        assertFalse(isAllowedDirectHost("192.0.2.1"))
        assertFalse(isAllowedDirectHost("198.51.100.1"))
        assertFalse(isAllowedDirectHost(ip(172, 15, 0, 1)))
        assertFalse(isAllowedDirectHost(ip(172, 32, 0, 1)))
        assertFalse(isAllowedDirectHost(ip(100, 63, 255, 255)))
        assertFalse(isAllowedDirectHost(ip(100, 128, 0, 1)))
        assertFalse(isAllowedDirectHost("2001:db8::1"))
        assertFalse(isAllowedDirectHost("mac.example"))
    }

    @Test
    fun fixedHostPolicyAcceptsValidDnsAndNonLoopbackUnicastOnly() {
        assertTrue(isAllowedFixedHost("mac.tailnet.ts.net"))
        assertTrue(isAllowedFixedHost("studio-01.home.arpa."))
        assertTrue(isAllowedFixedHost("192.0.2.10"))
        assertTrue(isAllowedFixedHost("fd00::1"))
        assertTrue(isAllowedFixedHost("2001:db8::1"))

        assertFalse(isAllowedFixedHost(""))
        assertFalse(isAllowedFixedHost("0.0.0.0"))
        assertFalse(isAllowedFixedHost("224.0.0.1"))
        assertFalse(isAllowedFixedHost("127.0.0.1"))
        assertTrue(isAllowedFixedHost("127.0.0.1", allowLoopback = true))
        assertFalse(isAllowedFixedHost("::1"))
        assertTrue(isAllowedFixedHost("::1", allowLoopback = true))
        assertFalse(isAllowedFixedHost("::"))
        assertFalse(isAllowedFixedHost("ff02::1"))
        assertFalse(isAllowedFixedHost("-bad.example"))
        assertFalse(isAllowedFixedHost("bad-.example"))
        assertFalse(isAllowedFixedHost("123.456"))
        assertFalse(isAllowedFixedHost("192.0.2.1:48791"))
    }

    @Test
    fun dialerRacesCandidatesAndConnectionFramesAndKeepsAlive() = runBlocking {
        ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).use { server ->
            val acceptJob = async(Dispatchers.IO) { server.accept() }
            val dialer = RealDirectDialer(connectTimeoutMs = 2_000L)
            val targets = listOf(
                DirectDialTarget.Host("192.0.2.1", 1), // Rejected by private-IP filter
                DirectDialTarget.Host("127.0.0.1", server.localPort),
            )
            // Loopback disabled rejects all candidates.
            assertNull(dialer.dial(targets, allowLoopback = false))

            val dialed = dialer.dial(targets, allowLoopback = true)
            assertNotNull(dialed)
            val peer = acceptJob.await()
            val conn = dialed!!.connection
            try {
                val peerIn = DataInputStream(peer.getInputStream())
                val peerOut = DataOutputStream(peer.getOutputStream())

                val outbound = "hello-direct".encodeToByteArray()
                conn.sendFrame(outbound, priority = true)
                val len = peerIn.readInt()
                val received = ByteArray(len)
                peerIn.readFully(received)
                assertArrayEquals(outbound, received)

                // Zero-length keepalive frame must be ignored by readFrame().
                peerOut.writeInt(0)
                val inbound = "ack-direct".encodeToByteArray()
                peerOut.writeInt(inbound.size)
                peerOut.write(inbound)
                peerOut.flush()

                val got = withTimeout(2_000L) { conn.readFrame() }
                assertArrayEquals(inbound, got)

                // Switching to background mode updates keepalive/timeout cleanly without dropping.
                conn.setBackgroundKeepalive(true)
                delay(50)
                peerOut.writeInt(inbound.size)
                peerOut.write(inbound)
                peerOut.flush()
                assertArrayEquals(inbound, withTimeout(2_000L) { conn.readFrame() })
            } finally {
                conn.close()
                peer.close()
            }
        }
    }

    @Test
    fun writerEmitsZeroLengthHeartbeatWhenIdle() = runBlocking {
        ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).use { server ->
            val acceptJob = async(Dispatchers.IO) { server.accept() }
            val raw = Socket("127.0.0.1", server.localPort)
            val peer = acceptJob.await()
            val conn = RealDirectConnection(
                socket = raw,
                target = DirectDialTarget.Host("127.0.0.1", server.localPort),
                foregroundKeepaliveMs = 80L,
                foregroundReadTimeoutMs = 2_000L,
            )
            try {
                val peerIn = DataInputStream(peer.getInputStream())
                val heartbeatLen = withTimeout(1_000L) {
                    async(Dispatchers.IO) { peerIn.readInt() }.await()
                }
                assertEquals(0, heartbeatLen)
            } finally {
                conn.close()
                peer.close()
            }
        }
    }

    @Test
    fun dialerReturnsWinnerImmediatelyWithoutWaitingForHangingSibling() = runBlocking {
        ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).use { server ->
            val acceptJob = async(Dispatchers.IO) { server.accept() }
            // 192.0.2.1 (RFC 5737 TEST-NET-1) is routed/blackholed on FixedHost while 127.0.0.1 answers immediately.
            val dialer = RealDirectDialer(connectTimeoutMs = 4_000L)
            val targets = listOf(
                DirectDialTarget.FixedHost("192.0.2.1", server.localPort),
                DirectDialTarget.Host("127.0.0.1", server.localPort),
            )
            val started = System.nanoTime()
            val dialed = withTimeout(1_500L) { dialer.dial(targets, allowLoopback = true) }
            val elapsedMs = (System.nanoTime() - started) / 1_000_000L
            assertNotNull(dialed)
            assertEquals("127.0.0.1", dialed!!.target.host)
            assertTrue(elapsedMs < 1_500L, "Expected fast winner without blocking on hanging sibling, took ${elapsedMs}ms")
            dialed.connection.close()
            acceptJob.await().close()
        }
    }

    @Test
    fun dialOfferVerifiesMutualAeadProofAndRejectsTamperedServer() = runBlocking {
        val secret = ByteArray(32) { (it + 11).toByte() }
        val offerId = "offer-test-1"
        val aad = offerId.encodeToByteArray()
        val serverProof = aeadSeal(secret, ByteArray(NONCE_BYTES) { 1 }, aad, ByteArray(0))

        // Happy path: valid mutual AEAD proof succeeds and frames flow cleanly.
        ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).use { server ->
            val peerJob = async(Dispatchers.IO) {
                val peer = server.accept()
                val input = DataInputStream(peer.getInputStream())
                val clientTag = ByteArray(TAG_BYTES)
                input.readFully(clientTag)
                aeadOpen(secret, ByteArray(NONCE_BYTES) { 0 }, aad, clientTag)
                peer.getOutputStream().write(serverProof)
                peer.getOutputStream().flush()
                peer
            }
            val offer = DirectOffer(offerId, listOf("192.0.2.1", "127.0.0.1"), server.localPort, encodeBase64Url(secret))
            val dialer = RealDirectDialer(connectTimeoutMs = 2_000L)
            assertNull(dialer.dialOffer(offer, allowLoopback = false))
            val dialed = dialer.dialOffer(offer, allowLoopback = true)
            assertNotNull(dialed)
            val peer = peerJob.await()
            try {
                val payload = "accel-frame".encodeToByteArray()
                dialed!!.connection.sendFrame(payload, priority = true)
                val peerIn = DataInputStream(peer.getInputStream())
                val len = peerIn.readInt()
                val got = ByteArray(len)
                peerIn.readFully(got)
                assertArrayEquals(payload, got)
            } finally {
                dialed!!.connection.close()
                peer.close()
            }
        }

        // Tampered server proof must be rejected cleanly.
        ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).use { server ->
            val peerJob = async(Dispatchers.IO) {
                val peer = server.accept()
                val clientTag = ByteArray(TAG_BYTES)
                DataInputStream(peer.getInputStream()).readFully(clientTag)
                val badProof = serverProof.copyOf().also { it[0] = (it[0].toInt() xor 0xFF).toByte() }
                peer.getOutputStream().write(badProof)
                peer.getOutputStream().flush()
                peer
            }
            val offer = DirectOffer(offerId, listOf("127.0.0.1"), server.localPort, encodeBase64Url(secret))
            val dialed = RealDirectDialer(connectTimeoutMs = 2_000L).dialOffer(offer, allowLoopback = true)
            assertNull(dialed)
            peerJob.await().close()
        }
    }
}
