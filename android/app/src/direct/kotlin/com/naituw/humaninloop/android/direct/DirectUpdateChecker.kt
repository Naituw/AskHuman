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
    private const val RELEASES = "https://api.github.com/repos/Naituw/AskHuman/releases?per_page=30"
    private val http = OkHttpClient.Builder().followSslRedirects(false).build()
    private val json = Json { ignoreUnknownKeys = true }
    // Match 3- or 4-part stable versions (e.g., v0.22.2 or 0.22.2.1), excluding prereleases and 5+ part numbers.
    private val versionPattern = Regex("""(?<![0-9A-Za-z])(?<!\d\.)[vV]?(\d+\.\d+\.\d+(?:\.\d+)?)(?![0-9A-Za-z-]|\.\d)""")
    private val currentVersionPattern = Regex("""^(\d+\.\d+\.\d+(?:\.\d+)?)(-[0-9A-Za-z.]+)?$""")
    private val digestPattern = Regex("[a-fA-F0-9]{64}")

    @Serializable
    internal data class Release(
        @SerialName("tag_name") val tag: String,
        val draft: Boolean,
        val prerelease: Boolean,
        val assets: List<Asset>,
    )

    @Serializable
    internal data class Asset(
        val name: String,
        @SerialName("browser_download_url") val url: String,
        val digest: String? = null,
    )

    internal data class Candidate(
        val version: String,
        val apk: Asset,
        val checksumAsset: Asset?,
    )

    internal fun parseVersion(text: String): List<Int>? {
        val raw = versionPattern.find(text)?.groupValues?.get(1) ?: return null
        val parts = raw.split('.').mapNotNull { it.toIntOrNull() }
        if (parts.size !in 3..4) return null
        return listOf(parts[0], parts[1], parts[2], parts.getOrElse(3) { 0 })
    }

    internal fun compareVersions(a: String, b: String): Int {
        val pa = requireNotNull(parseVersion(a)) { "Invalid version: $a" }
        val pb = requireNotNull(parseVersion(b)) { "Invalid version: $b" }
        for (i in 0 until 4) {
            if (pa[i] != pb[i]) return pa[i].compareTo(pb[i])
        }
        return 0
    }

    internal fun isNewer(version: String, current: String): Boolean {
        val currentMatch = currentVersionPattern.matchEntire(current.trim())
        if (currentMatch != null && currentMatch.groupValues[2].isNotEmpty()) {
            val baseComparison = compareVersions(version, currentMatch.groupValues[1])
            // A stable build with the same base version upgrades a prerelease build.
            return baseComparison >= 0
        }
        return compareVersions(version, current) > 0
    }

    internal fun selectBestCandidate(releases: List<Release>, currentVersion: String): Candidate? {
        val trimmedCurrent = currentVersion.trim()
        require(currentVersionPattern.matches(trimmedCurrent) || parseVersion(trimmedCurrent) != null) {
            "Invalid current version: $currentVersion"
        }
        var best: Candidate? = null
        for (release in releases) {
            if (release.draft || release.prerelease) continue
            val apk = release.assets.firstOrNull {
                it.name.endsWith(".apk", true) && !it.name.contains("debug", true) && !it.name.contains("play", true)
            } ?: continue
            val version = versionPattern.find(apk.name)?.groupValues?.get(1)
                ?: versionPattern.find(release.tag)?.groupValues?.get(1)
                ?: continue
            if (!isNewer(version, trimmedCurrent)) continue
            if (best == null || compareVersions(version, best.version) > 0) {
                val checksum = release.assets.find {
                    it.name == "${apk.name}.sha256" || it.name == apk.name.removeSuffix(".apk") + ".sha256"
                }
                best = Candidate(version, apk, checksum)
            }
        }
        return best
    }

    suspend fun check(currentVersion: String): DirectUpdateInfo? = withContext(Dispatchers.IO) {
        val releases = get(RELEASES) { json.decodeFromString<List<Release>>(it.string()) }
        val candidate = selectBestCandidate(releases, currentVersion) ?: return@withContext null
        val digest = if (candidate.checksumAsset != null) {
            get(candidate.checksumAsset.url) { it.string().trim().takeWhile { ch -> !ch.isWhitespace() } }
        } else {
            candidate.apk.digest?.removePrefix("sha256:")
        }
        if (digest != null && !digestPattern.matches(digest)) throw IOException("Invalid APK checksum")
        DirectUpdateInfo(candidate.version, candidate.apk.url, digest)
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
