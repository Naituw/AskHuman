package com.naituw.humaninloop.android.direct

import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import com.naituw.humaninloop.android.platform.DirectUpdateInfo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.ResponseBody
import java.io.File
import java.io.IOException
import java.security.DigestInputStream
import java.security.MessageDigest

object DirectUpdateChecker {
    private const val RELEASES = "https://api.github.com/repos/Naituw/AskHuman/releases"
    private val http = OkHttpClient.Builder().followSslRedirects(false).build()
    private val json = Json { ignoreUnknownKeys = true }
    private val versionPattern = Regex("""\d+\.\d+\.\d+""")
    private val digestPattern = Regex("[a-fA-F0-9]{64}")

    @Serializable
    private class Release(
        @SerialName("tag_name") val tag: String,
        val draft: Boolean,
        val prerelease: Boolean,
        val assets: List<Asset>,
    )

    @Serializable
    private class Asset(
        val name: String,
        @SerialName("browser_download_url") val url: String,
        val digest: String? = null,
    )

    suspend fun check(currentVersion: String): DirectUpdateInfo? = withContext(Dispatchers.IO) {
        val releases = get(RELEASES) { json.decodeFromString<List<Release>>(it.string()) }
        val current = requireNotNull(versionPattern.find(currentVersion)).value
        for (release in releases) {
            if (release.draft || release.prerelease) continue
            val apk = release.assets.firstOrNull {
                it.name.endsWith(".apk", true) && !it.name.contains("debug", true) && !it.name.contains("play", true)
            } ?: continue
            val version = versionPattern.find(apk.name)?.value ?: versionPattern.find(release.tag)?.value ?: continue
            if (!isNewer(version, current)) continue
            val checksum = release.assets.find {
                it.name == "${apk.name}.sha256" || it.name == apk.name.removeSuffix(".apk") + ".sha256"
            }
            val digest = if (checksum != null) {
                get(checksum.url) { it.string().trim().takeWhile { ch -> !ch.isWhitespace() } }
            } else {
                apk.digest?.removePrefix("sha256:")
            }
            if (digest != null && !digestPattern.matches(digest)) throw IOException("Invalid APK checksum")
            return@withContext DirectUpdateInfo(version, apk.url, digest)
        }
        null
    }

    private fun isNewer(version: String, current: String): Boolean {
        for ((next, old) in version.split('.').zip(current.split('.'))) {
            if (next.toInt() != old.toInt()) return next.toInt() > old.toInt()
        }
        return false
    }

    suspend fun downloadAndInstall(context: Context, update: DirectUpdateInfo) {
        val uri = withContext(Dispatchers.IO) {
            val expected = checkNotNull(update.sha256) { "No SHA-256 available for this release" }
            val directory = File(context.cacheDir, "updates").apply { mkdirs() }
            val apk = File.createTempFile("AskHuman-", ".apk", directory)
            try {
                val digest = MessageDigest.getInstance("SHA-256")
                get(update.apkUrl) { body ->
                    val stream = DigestInputStream(body.byteStream(), digest)
                    apk.outputStream().use { stream.copyTo(it) }
                }
                val actual = digest.digest().joinToString("") { "%02x".format(it) }
                if (!expected.equals(actual, ignoreCase = true)) throw IOException("APK checksum mismatch")
                FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", apk)
            } catch (error: Exception) {
                apk.delete()
                throw error
            }
        }
        withContext(Dispatchers.Main) {
            context.startActivity(
                Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }

    private fun <T> get(url: String, read: (ResponseBody) -> T): T {
        val request = Request.Builder().url(url).build()
        require(request.url.isHttps)
        return http.newCall(request).execute().use { response ->
            if (!response.isSuccessful) throw IOException("GitHub returned HTTP ${response.code}")
            read(response.body ?: throw IOException("Missing release data"))
        }
    }
}
