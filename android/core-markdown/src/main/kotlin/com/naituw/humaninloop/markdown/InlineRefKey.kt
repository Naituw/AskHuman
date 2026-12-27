package com.naituw.humaninloop.markdown

import java.nio.charset.CharacterCodingException
import java.security.MessageDigest

/** One-based, inclusive wire line numbers, including the full unsigned 32-bit range. */
data class LineRange(val start: Long, val end: Long)

data class NormalizedInlineHref(val canonical: String, val refKey: String, val lineRange: LineRange?)

object InlineRefKey {
    private const val BASE32 = "abcdefghijklmnopqrstuvwxyz234567"
    private val encodedRun = Regex("""(?:%[0-9a-fA-F]{2})++""")
    private val fragment = Regex("""[Ll]?([0-9]+)(?:-[Ll]?([0-9]+))?""")
    private val suffix = Regex(""":([0-9]+)(?:([:-])([0-9]+))?\z""")

    fun normalize(raw: String): NormalizedInlineHref? {
        val href = raw.trim(::isMarkdownSpace)
        val path = href.substringBefore('#').substringBefore('?')
        val (bare, lines) = stripTrailingLineCol(path)
        if (bare.isEmpty()) return null
        val canonical = percentDecodeLossy(bare)
        val range = parseFragmentLineRange(href.substringAfter('#', "")) ?: lines
        return NormalizedInlineHref(canonical, computeRefKey(canonical), range)
    }

    /** Decode complete UTF-8 runs. An invalid run stays byte-for-byte as written. */
    fun percentDecodeLossy(input: String): String = encodedRun.replace(input) { match ->
        val run = match.value
        val bytes = ByteArray(run.length / 3) { index ->
            val at = index * 3
            (run[at + 1].digitToInt(16) * 16 + run[at + 2].digitToInt(16)).toByte()
        }
        try {
            bytes.decodeToString(throwOnInvalidSequence = true)
        } catch (_: CharacterCodingException) {
            run
        }
    }

    fun parseFragmentLineRange(value: String): LineRange? {
        val (first, last) = fragment.matchEntire(value.trim(::isMarkdownSpace))?.destructured ?: return null
        return lineRange(first, last.ifEmpty { first })
    }

    internal fun stripTrailingLineCol(path: String): Pair<String, LineRange?> {
        val match = suffix.find(path) ?: return path to null
        val (first, separator, last) = match.destructured
        // An overflowing middle number is part of the path, leaving only a :line suffix.
        if (separator == ":" && first.toUIntOrNull() == null) {
            return path.substringBeforeLast(':') to lineRange(last, last)
        }
        val end = if (separator == "-") last else first
        return path.take(match.range.first) to lineRange(first, end)
    }

    private fun lineRange(first: String, last: String): LineRange? {
        val start = first.toUIntOrNull()?.toLong() ?: return null
        val end = last.toUIntOrNull()?.toLong() ?: return null
        return if (start == 0L) null else LineRange(start, maxOf(start, end))
    }

    /** The first 12 bytes of the domain-separated SHA-256 digest in unpadded lowercase base32. */
    fun computeRefKey(canonical: String): String {
        val hash = MessageDigest.getInstance("SHA-256")
        hash.update("askhuman.inline.ref\u0000".toByteArray())
        val digest = hash.digest(canonical.toByteArray())
        return buildString(20) {
            var accumulator = 0
            var bits = 0
            for (i in 0 until 12) {
                accumulator = (accumulator shl 8) or (digest[i].toInt() and 255)
                bits += 8
                while (bits >= 5) {
                    bits -= 5
                    append(BASE32[(accumulator ushr bits) and 31])
                }
            }
            append(BASE32[(accumulator shl (5 - bits)) and 31])
        }
    }
}
