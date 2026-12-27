package com.naituw.humaninloop.markdown

/** A backtick span closes only on a run the same length as its opener. */
internal fun String.codeSpanEnd(start: Int, length: Int): Int? {
    var i = start + length
    while (i < this.length) {
        val next = indexOf('`', i)
        if (next < 0) break
        i = runEnd(next)
        if (i - next == length) return i
    }
    return null
}

internal fun String.runEnd(start: Int): Int {
    var end = start + 1
    while (end < length && this[end] == this[start]) end++
    return end
}

internal val markdownEscape = Regex("""\\([!-/:-@\[-`{-~])""")

object TodoRefs {
    const val PREFIX = "askhuman://todo/"
    const val LABEL_CHARS = 30
    private const val MAX_ID_CHARS = 64
    private const val MAX_LABEL_BYTES = 500
    private val idPattern = Regex("[a-zA-Z0-9_-]{1,$MAX_ID_CHARS}")

    /** The range covers the whole link in the original Kotlin string. */
    data class Found(val label: String, val id: String, val range: IntRange)

    fun isValidId(id: String): Boolean = idPattern.matches(id)

    private fun String.hasTodoPrefix(): Boolean =
        startsWith(PREFIX, ignoreCase = true) && PREFIX.indices.all { this[it].code < 128 }

    fun isTodoTarget(target: String): Boolean = target.trimStart(::isMarkdownSpace).hasTodoPrefix()

    fun idOfHref(target: String): String? {
        val href = target.trim(::isMarkdownSpace)
        if (!href.hasTodoPrefix()) return null
        return href.drop(PREFIX.length).takeIf(::isValidId)
    }

    fun idOfReference(raw: String): String? {
        val text = raw.trim(::isMarkdownSpace)
        return idOfHref(text) ?: find(text).singleOrNull()?.takeIf { it.range == text.indices }?.id
    }

    fun href(id: String): String = PREFIX + id

    fun labelFor(text: String): String = PreviewLine.clip(text.singleLine(), LABEL_CHARS)
        .replace('[', '(').replace(']', ')').replace('\\', '/').replace('`', '\'')
        .ifEmpty { "todo" }

    fun link(text: String, id: String): String = "[${labelFor(text)}](${href(id)})"

    fun plain(label: String, id: String): String =
        "📌 ${label.trim(::isMarkdownSpace).ifEmpty { "todo" }} (#${id.take(8)})"

    fun flatten(text: String): String {
        val refs = find(text)
        if (refs.isEmpty()) return text
        return buildString {
            var start = 0
            for (ref in refs) {
                append(text, start, ref.range.first)
                append(plain(ref.label, ref.id))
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
                '\\' -> i += 2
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

    private val fence = Regex(""" {0,3}(`{3,}|~{3,})""")

    private fun fenceEnd(text: String, start: Int): Int? {
        val marker = fence.matchAt(text, start)?.groupValues?.get(1) ?: return null
        var i = start
        while (true) {
            i = text.indexOf('\n', i) + 1
            if (i == 0) return text.length
            while (text.getOrNull(i) == ' ') i++
            if (!text.startsWith(marker, i)) continue
            val end = text.indexOf('\n', i).let { if (it < 0) text.length else it + 1 }
            if (text.substring(text.runEnd(i), end).all(::isMarkdownSpace)) return end
        }
    }

    private fun referenceAt(text: String, open: Int): Found? {
        val start = open + 1
        var i = start
        while (i < text.length && i - start <= MAX_LABEL_BYTES) {
            when (text[i]) {
                '\\' -> i += 2
                '[', '\n' -> return null
                ']' -> break
                else -> i++
            }
        }
        if (i - start > MAX_LABEL_BYTES || !text.startsWith("](", i)) return null
        val label = text.substring(start, i)
        if (label.toByteArray().size > MAX_LABEL_BYTES) return null
        val target = i + 2
        val reach = PREFIX.length + MAX_ID_CHARS + 16
        val close = (target until minOf(target + reach, text.length)).firstOrNull { text[it] == ')' } ?: return null
        val href = text.substring(target, close)
        if (href.toByteArray().size >= reach) return null
        val id = idOfHref(href) ?: return null
        return Found(label.replace(markdownEscape, "$1"), id, open..close)
    }
}
