package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.BrokerConnection
import com.naituw.humaninloop.protocol.KEY_BYTES
import com.naituw.humaninloop.protocol.KID_PAIR
import com.naituw.humaninloop.protocol.PushProbeAck
import kotlinx.serialization.Serializable
import java.net.URI

@Serializable
data class BrokerConfig(
    val host: String,
    val port: Int,
    val wsPort: Int,
    val username: String,
    val password: String,
    val relayUrl: String,
    val insecureLocal: Boolean = false,
    val lastVia: String? = null,
) {
    constructor(connection: BrokerConnection) : this(
        connection.host, connection.port, connection.wsPort,
        connection.username, connection.password, connection.relayUrl,
    )

    fun sameAccount(other: BrokerConfig): Boolean =
        host.equals(other.host, ignoreCase = true) && username == other.username

    override fun toString() = "BrokerConfig(…)"
}

@Serializable
data class DirectEndpoint(
    val port: Int,
    val fixedHost: String? = null,
    val hosts: List<String> = emptyList(),
    val relayUrl: String = "",
) {
    init {
        require(port in 1..65535) { "Invalid direct port" }
    }
}

@Serializable
data class PairedMacSecret(
    val macId: String,
    val macName: String,
    val macIcon: String? = null,
    val kid: Int = KID_PAIR,
    val m2p: ByteArray,
    val p2m: ByteArray,
    val pairedAtMs: Long,
    val platform: String? = null,
    val direct: DirectEndpoint? = null,
    val relayUrl: String? = null,
) {
    val isDirect: Boolean get() = direct != null

    fun effectiveRelayUrl(brokerRelayUrl: String?): String =
        direct?.relayUrl ?: relayUrl ?: brokerRelayUrl.orEmpty()

    init {
        require(m2p.size == KEY_BYTES && p2m.size == KEY_BYTES)
    }

    override fun equals(other: Any?): Boolean = other is PairedMacSecret &&
        macId == other.macId && macName == other.macName && macIcon == other.macIcon &&
        kid == other.kid && pairedAtMs == other.pairedAtMs && platform == other.platform &&
        direct == other.direct && relayUrl == other.relayUrl &&
        m2p.contentEquals(other.m2p) && p2m.contentEquals(other.p2m)

    override fun hashCode(): Int = macId.hashCode()

    override fun toString() = "PairedMacSecret(…)"
}

/** Relay paths can be case-sensitive, even when the host names are equivalent. */
fun normalizeRelayUrl(url: String): String {
    if (url.isBlank()) return ""
    val uri = URI.create(url.trim()).normalize()
    require(uri.scheme != null && uri.host != null) { "Expected an absolute relay URL" }
    val scheme = uri.scheme.lowercase()
    return buildString {
        append(scheme).append("://")
        uri.rawUserInfo?.let { append(it).append('@') }
        append(uri.host.lowercase())
        if (uri.port != -1 && !(scheme == "https" && uri.port == 443) && !(scheme == "http" && uri.port == 80)) {
            append(':').append(uri.port)
        }
        append(uri.rawPath.trimEnd('/'))
        uri.rawQuery?.let { append('?').append(it) }
    }
}

const val UNIFIED_PUSH_VAULT_KEY = "unifiedpush://direct"

@Serializable
data class UnifiedPushKeyPair(
    val privateKeyPkcs8: String,
    val p256dh: String,
    val auth: String,
) {
    override fun toString() = "UnifiedPushKeyPair(…)"
}

@Serializable
data class CachedPushRegistration(
    val relayUrl: String,
    val provider: String,
    val tokenDigest: String,
    val tokenKind: String,
    val env: String,
    val handle: String,
    val expiresAtSec: Long,
    val verifiedByMac: Map<String, Long> = emptyMap(),
    val verifiedExpiryByMac: Map<String, Long> = emptyMap(),
    val p256dh: String? = null,
    val auth: String? = null,
) {
    fun matchesFcmToken(environment: String, digest: String, nowSec: Long): Boolean =
        provider == "fcm" && env == environment && tokenDigest == digest && expiresAtSec > nowSec

    fun matchesUnifiedPush(endpoint: String, key: String, authSecret: String, nowSec: Long): Boolean =
        provider == "unifiedpush" && handle == endpoint && p256dh == key && auth == authSecret && expiresAtSec > nowSec

    fun expiresAtForMac(macId: String): Long = verifiedExpiryByMac[macId] ?: expiresAtSec

    fun isMacVerifiedLive(macId: String, nowSec: Long): Boolean =
        macId in verifiedByMac && expiresAtForMac(macId) > nowSec

    override fun toString() = "CachedPushRegistration(…)"
}

@Serializable
data class PendingProbeAck(
    val macId: String,
    val probeNonce: String,
    val regGeneration: Long,
    val receivedAtMs: Long,
    val wasBackgroundLocked: Boolean,
    val deadlineMs: Long? = null,
) {
    fun toWire() = PushProbeAck(probeNonce, regGeneration.toULong())

    override fun toString() = "PendingProbeAck(…)"
}
