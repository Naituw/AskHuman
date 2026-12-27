package com.naituw.humaninloop.android.push

import com.naituw.humaninloop.android.BuildConfig
import com.naituw.humaninloop.protocol.sha256Hex
import com.naituw.humaninloop.store.CachedPushRegistration
import com.naituw.humaninloop.store.normalizeRelayUrl
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.util.concurrent.TimeUnit

@Serializable
data class RelayHealth(
    val ok: Boolean,
    val v: Int,
    val apns: Boolean,
    val fcm: Boolean = false,
    val providers: List<String> = emptyList(),
)

@Serializable
private class RegistrationResponse(val handle: String, val expiresAt: Long)

/** Blocking relay operations for worker threads. A redirect must never forward a device token. */
class PushRelayHttpClient(url: String) {
    private val relayUrl = normalizeRelayUrl(url)
    private val base = relayUrl.toHttpUrl()

    init {
        require(base.isHttps || (BuildConfig.DEBUG && base.host in setOf("localhost", "127.0.0.1", "::1"))) {
            "The push relay requires HTTPS"
        }
    }

    fun health(): RelayHealth = parseHealth(execute(request("health").get().build()))

    internal fun parseHealth(response: String): RelayHealth {
        val result = json.decodeFromString<RelayHealth>(response)
        if (!result.ok || result.v != 1) throw IOException("Unsupported push relay")
        return result
    }

    fun register(token: String, tokenKind: String = "fcm_token"): CachedPushRegistration {
        require(tokenKind == "fcm_token" || tokenKind == "fid")
        val body = buildJsonObject {
            put("provider", "fcm")
            put("token", token)
            put("tokenKind", tokenKind)
            put("packageId", BuildConfig.APPLICATION_ID)
            put("env", BuildConfig.PUSH_ENV)
        }.toString().toRequestBody("application/json".toMediaType())
        val response = json.decodeFromString<RegistrationResponse>(execute(request("register").post(body).build()))
        if (!response.handle.startsWith("v2.") || response.handle.length > 2048) {
            throw IOException("Invalid FCM registration handle")
        }
        return CachedPushRegistration(
            relayUrl, "fcm", sha256Hex(token.encodeToByteArray()), tokenKind,
            BuildConfig.PUSH_ENV, response.handle, response.expiresAt,
        )
    }

    private fun request(path: String) =
        Request.Builder().url(base.newBuilder().addPathSegments("v1/$path").build())

    private fun execute(request: Request): String = http.newCall(request).execute().use { response ->
        if (!response.isSuccessful) throw IOException("Push relay returned HTTP ${response.code}")
        response.body?.string() ?: throw IOException("Missing push relay response")
    }

    private companion object {
        val json = Json { ignoreUnknownKeys = true }
        val http = OkHttpClient.Builder()
            .callTimeout(10, TimeUnit.SECONDS)
            .followRedirects(false)
            .build()
    }
}
