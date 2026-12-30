package com.naituw.humaninloop.markdown

import java.net.URI
import java.net.URISyntaxException

sealed interface LinkAction {
    data class TodoRef(val id: String) : LinkAction
    data class AgentRef(val key: String, val kind: String, val id: String) : LinkAction
    data class LocalFile(val path: String, val lineStart: Long?, val lineEnd: Long?, val refKey: String) : LinkAction
    data class Localhost(val url: String, val host: String, val port: Int) : LinkAction
    data class ExternalWeb(val url: String) : LinkAction
    data class Rejected(val reason: String) : LinkAction
}

object LinkPolicy {
    private val scheme = Regex("""^[A-Za-z][A-Za-z0-9+.-]*:""")
    private val drive = Regex("""^[A-Za-z]:[/\\](?![/\\])""")
    private val loopback = setOf("localhost", "127.0.0.1", "::1")

    /** Only the message's registered keys authorize host files. Never open [LinkAction.LocalFile.path] on the phone. */
    fun classify(href: String, allowedRefKeys: Set<String> = emptySet()): LinkAction {
        val url = href.trim(::isMarkdownSpace)
        if (url.isEmpty() || url.any(Char::isISOControl)) return LinkAction.Rejected("Invalid link")
        val prefix = scheme.find(url)?.value?.lowercase()
        when (prefix) {
            "askhuman:" -> {
                TodoRefs.idOfHref(url)?.let { return LinkAction.TodoRef(it) }
                AgentRefs.parseHref(url)?.let { return LinkAction.AgentRef(it.key, it.kind, it.id) }
                return LinkAction.Rejected("Invalid internal reference")
            }
            "http:", "https:" -> return web(url)
            "file:" -> if (!url.startsWith("file://", ignoreCase = true)) return LinkAction.Rejected("Invalid file URL")
            null -> Unit
            // "README.md:42" looks like a scheme until normalization removes the line suffix.
            else -> if ('.' !in prefix && !drive.containsMatchIn(url)) return LinkAction.Rejected("Unsupported scheme")
        }

        val ref = InlineRefKey.normalize(url) ?: return LinkAction.Rejected("Missing file path")
        val path = localPath(ref.canonical, prefix == "file:") ?: return LinkAction.Rejected("Invalid file path")
        if (ref.refKey !in allowedRefKeys) return LinkAction.Rejected("Unregistered inline file")
        return LinkAction.LocalFile(path, ref.lineRange?.start, ref.lineRange?.end, ref.refKey)
    }

    private fun web(url: String): LinkAction {
        val uri = try {
            URI(url)
        } catch (_: URISyntaxException) {
            return LinkAction.Rejected("Invalid web URL")
        }
        val host = uri.host?.lowercase()?.removeSurrounding("[", "]")
        if (host.isNullOrEmpty() || uri.rawUserInfo != null || uri.rawAuthority.endsWith(':')) {
            return LinkAction.Rejected("Invalid web authority")
        }
        val port = when {
            uri.port != -1 -> uri.port
            uri.scheme.equals("https", ignoreCase = true) -> 443
            else -> 80
        }
        if (port !in 1..65535) return LinkAction.Rejected("Invalid web port")
        return if (host in loopback) LinkAction.Localhost(url, host, port) else LinkAction.ExternalWeb(url)
    }

    private fun localPath(canonical: String, fileUrl: Boolean): String? {
        var path = canonical
        if (fileUrl) {
            val rest = path.drop("file://".length)
            path = when {
                rest.startsWith('/') -> rest
                rest.startsWith("localhost/", ignoreCase = true) -> rest.drop("localhost".length)
                else -> return null
            }
            if (drive.containsMatchIn(path.drop(1))) path = path.drop(1)
        }
        if (path.isBlank() || path.any(Char::isISOControl) || path.startsWith('#')) return null
        if (path.startsWith("//") || path.startsWith('\\')) return null
        if (scheme.containsMatchIn(path) && !drive.containsMatchIn(path)) return null
        var depth = 0
        for (part in path.split('/', '\\')) {
            when (part) {
                "", "." -> Unit
                ".." -> if (--depth < 0) return null
                else -> depth++
            }
        }
        return path
    }
}
