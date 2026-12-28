package com.naituw.humaninloop.protocol

import kotlinx.serialization.Required
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.Transient
import java.net.URI

private inline fun <reified T> encodeCode(prefix: String, value: T): String =
    prefix + encodeBase64Url(WireCodec.json.encodeToString(value).encodeToByteArray())

private inline fun <reified T> decodeCode(prefix: String, text: String): T {
    val code = text.trim()
    require(code.startsWith(prefix)) { "Unexpected code prefix" }
    val data = decodeBase64Url(code.substring(prefix.length).trim())
    return try {
        WireCodec.json.decodeFromString<T>(data.utf8())
    } catch (_: SerializationException) {
        // A serialization exception can include the input, which contains credentials.
        throw IllegalArgumentException("Invalid code payload")
    }
}

internal fun validateRelayUrl(relayUrl: String) {
    if (relayUrl.isBlank()) return
    val uri = URI.create(relayUrl.trim())
    val isLoopbackHttp = uri.scheme.equals("http", ignoreCase = true) &&
        uri.host?.lowercase() in setOf("127.0.0.1", "localhost", "::1", "[::1]")
    require((uri.scheme.equals("https", ignoreCase = true) || isLoopbackHttp) && uri.host != null) {
        "Invalid relay URL"
    }
}

@Serializable
data class BrokerConnection(
    @Required val v: Int = PROTO_VERSION,
    @SerialName("h") val host: String,
    @SerialName("p") val port: Int,
    @SerialName("w") val wsPort: Int,
    @SerialName("u") val username: String,
    @SerialName("pw") val password: String,
    @SerialName("r") val relayUrl: String,
) {
    internal fun validate() {
        require(v == PROTO_VERSION) { "Unsupported connection version" }
        require(host.isNotBlank() && isValidBrokerUser(username)) { "Invalid broker host or user" }
        require('\u0000' !in password && password.encodeToByteArray().size <= 65535) { "Invalid broker password" }
        require(port in 0..65535 && wsPort in 0..65535 && (port > 0 || wsPort > 0)) { "Invalid broker port" }
        validateRelayUrl(relayUrl)
    }

    fun encode(): String = encodeCode(PREFIX, this)

    override fun toString() = "BrokerConnection(…)"

    companion object {
        const val PREFIX = "ahconn1."

        fun decode(text: String): BrokerConnection {
            val broker = decodeCode<BrokerConnection>(PREFIX, text)
            return broker.copy(
                host = broker.host.trim(),
                username = broker.username.trim(),
                relayUrl = broker.relayUrl.trim(),
            ).also { it.validate() }
        }
    }
}

@Serializable
data class PairCode(
    @Required val v: Int = PROTO_VERSION,
    @SerialName("h") val host: String,
    @SerialName("p") val port: Int,
    @SerialName("w") val wsPort: Int,
    @SerialName("u") val username: String,
    @SerialName("pw") val password: String,
    @SerialName("r") val relayUrl: String,
    @SerialName("m") val macId: String,
    @SerialName("mn") val macName: String,
    @SerialName("t") val ticketId: String,
    @SerialName("ts") val ticketSecret: String,
    @SerialName("ek") val macPubKey: String,
    @SerialName("x") val expiresAt: Long,
    @SerialName("dm") val directMode: Boolean? = null,
    @SerialName("dh") val directHosts: List<String>? = null,
    @SerialName("dp") val directPort: Int? = null,
    @SerialName("df") val directFixedHost: String? = null,
) {
    val isDirect: Boolean get() = directMode == true

    @Transient val broker: BrokerConnection? =
        if (isDirect) null else BrokerConnection(v, host, port, wsPort, username, password, relayUrl)

    init {
        require(v == PROTO_VERSION) { "Unsupported pairing version" }
        if (isDirect) {
            require(username == DIRECT_USER) { "Invalid direct mode user" }
            require(directPort != null && directPort in 1..65535) { "Invalid direct mode port" }
            validateRelayUrl(relayUrl)
        } else {
            broker!!.validate()
        }
        require(isValidId(macId) && isValidId(ticketId)) { "Invalid pairing ID" }
        require(decodeBase64Url(ticketSecret).size == KEY_BYTES && decodeBase64Url(macPubKey).size == KEY_BYTES) {
            "Invalid pairing key length"
        }
    }

    fun encode(): String = encodeCode(PREFIX, this)

    override fun toString() = "PairCode(…)"

    companion object {
        const val PREFIX = "ahpair1."

        fun decode(text: String, nowSecs: Long = System.currentTimeMillis() / 1000): PairCode {
            val code = decodeCode<PairCode>(PREFIX, text)
            require(code.expiresAt > nowSecs) { "Expired pairing ticket" }
            return code
        }
    }
}
