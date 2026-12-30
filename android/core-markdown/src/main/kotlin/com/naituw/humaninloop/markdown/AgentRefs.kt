package com.naituw.humaninloop.markdown

object AgentRefs {
    const val PREFIX = "askhuman://agent/"
    const val MIN_ID_CHARS = 4
    const val MAX_ID_CHARS = 128
    const val LABEL_CHARS = 30
    const val SHORT_ID_DEFAULT_CHARS = 8
    const val SHORT_ID_UUIDV7_CHARS = 18

    private const val MAX_KIND_CHARS = 16
    private const val MAX_LABEL_BYTES = 500

    private val kindLabels = mapOf(
        "claude" to "Claude Code",
        "codex" to "Codex",
        "cursor" to "Cursor",
        "grok" to "Grok",
        "pi" to "Pi",
        "antigravity" to "Antigravity",
        "dsh" to "DeepSeek Harness",
    )

    data class Target(val kind: String, val id: String) {
        val key: String get() = "$kind:$id"
    }

    /** The range covers the whole link in the original Kotlin string. */
    data class Found(val label: String, val target: Target, val range: IntRange)

    fun normalizeKind(raw: String): String? = raw.toAsciiLowerOrNull()?.takeIf { it in kindLabels }

    fun kindLabel(kind: String): String = kindLabels[normalizeKind(kind)] ?: kind

    fun isValidId(id: String): Boolean {
        if (id.length !in MIN_ID_CHARS..MAX_ID_CHARS) return false
        if (".." in id) return false
        for (c in id) {
            val ok = c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c == '_' || c == '.' || c == '-'
            if (!ok) return false
        }
        return true
    }

    fun isUuidV7(id: String): Boolean {
        if (id.length != 36) return false
        if (id[8] != '-' || id[13] != '-' || id[18] != '-' || id[23] != '-') return false
        if (id[14] != '7') return false
        val variant = id[19]
        if (variant != '8' && variant != '9' && variant != 'a' && variant != 'b' && variant != 'A' && variant != 'B') {
            return false
        }
        for (i in 0 until 36) {
            if (i == 8 || i == 13 || i == 18 || i == 23) continue
            val c = id[i]
            val hex = c in '0'..'9' || c in 'a'..'f' || c in 'A'..'F'
            if (!hex) return false
        }
        return true
    }

    fun isAgentTarget(target: String): Boolean = target.trimStart(::isMarkdownSpace).hasAgentPrefix()

    fun parseKey(raw: String): Target? {
        val trimmed = raw.trim(::isMarkdownSpace)
        val colon = trimmed.indexOf(':')
        if (colon <= 0) return null
        val kind = normalizeKind(trimmed.substring(0, colon)) ?: return null
        val id = trimmed.substring(colon + 1)
        return if (isValidId(id)) Target(kind, id) else null
    }

    fun parseHref(target: String): Target? {
        val href = target.trim(::isMarkdownSpace)
        if (!href.hasAgentPrefix()) return null
        val rest = href.substring(PREFIX.length)
        val colon = rest.indexOf(':')
        if (colon <= 0) return null
        val kind = normalizeKind(rest.substring(0, colon)) ?: return null
        val id = rest.substring(colon + 1)
        return if (isValidId(id)) Target(kind, id) else null
    }

    fun targetOfReference(raw: String): String? {
        val text = raw.trim(::isMarkdownSpace)
        parseHref(text)?.let { return it.key }
        parseKey(text)?.let { return it.key }
        return find(text).singleOrNull()?.takeIf { it.range == text.indices }?.target?.key
    }

    fun href(kind: String, id: String): String = "$PREFIX${normalizeKind(kind) ?: kind.lowercase()}:$id"

    fun labelFor(text: String): String {
        val out = StringBuilder()
        var chars = 0
        var pendingSpace = false
        var i = 0
        while (i < text.length) {
            val cp = text.codePointAt(i)
            i += Character.charCount(cp)
            if (Character.isWhitespace(cp) || Character.isSpaceChar(cp)) {
                pendingSpace = out.isNotEmpty()
                continue
            }
            val spaceCount = if (pendingSpace) 1 else 0
            if (chars + spaceCount + 1 > LABEL_CHARS) {
                out.append('…')
                return out.toString()
            }
            if (pendingSpace) {
                out.append(' ')
                chars++
                pendingSpace = false
            }
            when (cp) {
                '['.code -> out.append('(')
                ']'.code -> out.append(')')
                '\\'.code -> out.append('/')
                '`'.code -> out.append('\'')
                else -> out.appendCodePoint(cp)
            }
            chars++
        }
        return if (out.isEmpty()) "session" else out.toString()
    }

    fun link(kind: String, idOrShort: String, title: String? = null): String =
        "[${labelFor(title.orEmpty())}](${href(kind, idOrShort)})"

    fun tryLink(kind: String, idOrShort: String, title: String? = null): String? {
        val normalized = normalizeKind(kind) ?: return null
        if (!isValidId(idOrShort)) return null
        return "[${labelFor(title.orEmpty())}](${href(normalized, idOrShort)})"
    }

    fun shortId(sessionId: String, peersOfSameKind: Iterable<String> = emptyList()): String {
        val minLen = if (isUuidV7(sessionId)) SHORT_ID_UUIDV7_CHARS else SHORT_ID_DEFAULT_CHARS
        val offsets = ArrayList<Int>(sessionId.length + 1)
        var i = 0
        while (i < sessionId.length) {
            offsets.add(i)
            i += Character.charCount(sessionId.codePointAt(i))
        }
        offsets.add(sessionId.length)
        val totalChars = offsets.size - 1
        if (totalChars <= minLen) return sessionId
        val others = peersOfSameKind.filter { it != sessionId && it.isNotEmpty() }
        var len = minLen
        while (len < totalChars) {
            val candidate = sessionId.substring(0, offsets[len])
            if (others.any { it.startsWith(candidate) }) {
                len++
            } else {
                break
            }
        }
        return sessionId.substring(0, offsets[len])
    }

    fun plain(kind: String, authorLabel: String, liveTitle: String? = null): String {
        val agentLabel = kindLabel(kind)
        val title = liveTitle?.let(::cleanTitleSingleLine)
            ?: authorLabel.trim(::isMarkdownSpace).takeIf { it.isNotEmpty() }
        return if (title != null) "[$agentLabel] $title" else "[$agentLabel]"
    }

    fun flatten(text: String, titles: Map<String, String> = emptyMap()): String =
        flattenWith(text) { titles[it.key] }

    fun flattenWith(text: String, resolveTitle: (Target) -> String?): String {
        val refs = find(text)
        if (refs.isEmpty()) return text
        return buildString(text.length) {
            var start = 0
            for (ref in refs) {
                append(text, start, ref.range.first)
                append(plain(ref.target.kind, ref.label, resolveTitle(ref.target)))
                start = ref.range.last + 1
            }
            append(text, start, text.length)
        }
    }

    fun find(text: String): List<Found> {
        if (!text.contains(PREFIX, ignoreCase = true)) return emptyList()
        val refs = mutableListOf<Found>()
        var i = 0
        while (i < text.length) {
            if (i == 0 || text[i - 1] == '\n') {
                val end = fenceEnd(text, i)
                if (end != null) {
                    i = end
                    continue
                }
            }
            when (text[i]) {
                '\\' -> i += if (text.getOrNull(i + 1)?.isAsciiPunctuation() == true) 2 else 1
                '`' -> {
                    val end = text.runEnd(i)
                    i = text.codeSpanEnd(i, end - i) ?: end
                }
                '[' -> {
                    val ref = if (text.getOrNull(i - 1) == '!') null else referenceAt(text, i)
                    if (ref != null) refs.add(ref)
                    i = (ref?.range?.last ?: i) + 1
                }
                else -> i++
            }
        }
        return refs
    }

    private fun String.toAsciiLowerOrNull(): String? {
        val out = CharArray(length)
        for (i in indices) {
            val c = this[i]
            if (c.code >= 128) return null
            out[i] = if (c in 'A'..'Z') (c.code + 32).toChar() else c
        }
        return String(out)
    }

    private fun String.hasAgentPrefix(): Boolean {
        if (length < PREFIX.length) return false
        for (i in PREFIX.indices) {
            val c = this[i]
            if (c.code >= 128) return false
            val lower = if (c in 'A'..'Z') (c.code + 32).toChar() else c
            if (lower != PREFIX[i]) return false
        }
        return true
    }

    private fun Char.isAsciiPunctuation(): Boolean =
        this in '!'..'/' || this in ':'..'@' || this in '['..'`' || this in '{'..'~'

    private fun unescapeLabel(label: String): String {
        if ('\\' !in label) return label
        val out = StringBuilder(label.length)
        var i = 0
        while (i < label.length) {
            val c = label[i]
            if (c == '\\' && label.getOrNull(i + 1)?.isAsciiPunctuation() == true) {
                out.append(label[i + 1])
                i += 2
            } else {
                out.append(c)
                i++
            }
        }
        return out.toString()
    }

    private fun cleanTitleSingleLine(raw: String): String? {
        val cleaned = buildString(raw.length) {
            for (c in raw) append(if (Character.isISOControl(c)) ' ' else c)
        }.singleLine()
        return cleaned.ifEmpty { null }
    }

    private fun fenceEnd(text: String, start: Int): Int? {
        var indent = 0
        while (indent < 4 && start + indent < text.length && text[start + indent] == ' ') indent++
        if (indent > 3) return null
        val pos = start + indent
        if (pos >= text.length) return null
        val markerChar = text[pos]
        if (markerChar != '`' && markerChar != '~') return null
        val runEnd = text.runEnd(pos)
        val markerLen = runEnd - pos
        if (markerLen < 3) return null
        var i = text.indexOf('\n', runEnd)
        if (i < 0) return text.length
        i++
        while (i < text.length) {
            val lineEnd = text.indexOf('\n', i).let { if (it < 0) text.length else it + 1 }
            var j = i
            while (j < lineEnd && text[j] == ' ') j++
            if (j < lineEnd && text[j] == markerChar) {
                val closeRunEnd = text.runEnd(j)
                if (closeRunEnd - j >= markerLen && text.substring(closeRunEnd, lineEnd).all(::isMarkdownSpace)) {
                    return lineEnd
                }
            }
            i = lineEnd
        }
        return text.length
    }

    private fun referenceAt(text: String, open: Int): Found? {
        val start = open + 1
        var i = start
        while (i < text.length && i - start <= MAX_LABEL_BYTES) {
            when (text[i]) {
                '\\' -> i += if (text.getOrNull(i + 1)?.isAsciiPunctuation() == true) 2 else 1
                '[', '\n' -> return null
                ']' -> break
                else -> i++
            }
        }
        if (i >= text.length || i - start > MAX_LABEL_BYTES || !text.startsWith("](", i)) return null
        val label = text.substring(start, i)
        if (label.toByteArray(Charsets.UTF_8).size > MAX_LABEL_BYTES) return null
        val targetStart = i + 2
        val reach = PREFIX.length + MAX_KIND_CHARS + 1 + MAX_ID_CHARS + 16
        val close = (targetStart until minOf(targetStart + reach, text.length))
            .firstOrNull { text[it] == ')' } ?: return null
        val rawHref = text.substring(targetStart, close)
        if (rawHref.toByteArray(Charsets.UTF_8).size >= reach) return null
        val target = parseHref(rawHref) ?: return null
        return Found(unescapeLabel(label), target, open..close)
    }
}
