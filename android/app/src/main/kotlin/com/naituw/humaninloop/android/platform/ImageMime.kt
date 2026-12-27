package com.naituw.humaninloop.android.platform

import java.nio.ByteBuffer

fun sniffImageMime(bytes: ByteArray, fallback: String): String {
    val header = String(bytes, 0, minOf(12, bytes.size), Charsets.ISO_8859_1)
    when {
        header.startsWith("\u0089PNG\r\n\u001a\n") -> return "image/png"
        header.startsWith("\u00ff\u00d8\u00ff") -> return "image/jpeg"
        header.startsWith("GIF87a") || header.startsWith("GIF89a") -> return "image/gif"
        header.startsWith("RIFF") && header.startsWith("WEBP", 8) -> return "image/webp"
        header.startsWith("ftyp", 4) -> {
            val boxSize = ByteBuffer.wrap(bytes).int.toUInt()
            val (brandStart, end) = when {
                boxSize == 1u -> {
                    if (bytes.size < 20) return fallback
                    val extended = ByteBuffer.wrap(bytes, 8, 8).long
                    if (extended < 20L) return fallback
                    16 to minOf(extended, bytes.size.toLong()).toInt()
                }
                boxSize == 0u -> 8 to bytes.size
                else -> 8 to minOf(boxSize, bytes.size.toUInt()).toInt()
            }
            val minorVersionOffset = brandStart + 4
            var heic = false
            // A generic HEIF major brand can precede a more specific AVIF compatible brand.
            for (offset in brandStart..end - 4 step 4) {
                if (offset == minorVersionOffset) continue
                when (String(bytes, offset, 4, Charsets.US_ASCII)) {
                    "avif", "avis", "MA1A", "MA1B" -> return "image/avif"
                    "heic", "heix", "hevc", "hevx", "heim", "heis", "mif1", "msf1" -> heic = true
                }
            }
            return if (heic) "image/heic" else fallback
        }
    }
    val prefix = bytes.decodeToString(endIndex = minOf(bytes.size, 512)).trimStart()
    return if (prefix.startsWith("<svg") || (prefix.startsWith("<?xml") && "<svg" in prefix)) {
        "image/svg+xml"
    } else fallback
}

fun imageExtensionForMime(mime: String): String = when (mime) {
    "image/avif" -> "avif"
    "image/heic" -> "heic"
    "image/png" -> "png"
    "image/jpeg" -> "jpg"
    "image/webp" -> "webp"
    "image/gif" -> "gif"
    "image/svg+xml" -> "svg"
    else -> "bin"
}

fun imageFormatLabel(mime: String): String = when (mime) {
    "image/webp" -> "WebP"
    "image/svg+xml" -> "SVG"
    else -> mime.substringAfter('/').uppercase()
}
