package com.naituw.humaninloop.android.ui.request

import com.naituw.humaninloop.android.webview.AgentRefRenderEntry
import com.naituw.humaninloop.markdown.AgentRefs
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.RefView
import java.util.Locale

internal sealed interface AgentRefTapDecision {
    data class OpenAgent(val resolvedId: String) : AgentRefTapDecision
    data object Ambiguous : AgentRefTapDecision
    data object Gone : AgentRefTapDecision
}

internal object AgentRefResolver {
    /**
     * Merges live [liveAgents] (for one Mac) over the message's pinned `kind == "agent"` [refs]
     * sidecar, and also resolves any inline `askhuman://agent/...` references present in [source]
     * that were not carried in [refs].
     */
    fun merge(
        refs: List<RefView>,
        liveAgents: Map<String, AgentView>,
        macOnline: Boolean = true,
        source: String = "",
    ): Map<String, AgentRefRenderEntry> {
        val sourceTargets = if (source.isEmpty()) emptyList() else AgentRefs.find(source).map { it.target }
        return merge(refs, liveAgents, macOnline, sourceTargets)
    }

    /**
     * Overload accepting pre-parsed [sourceTargets] so Compose callers avoid rescanning Markdown
     * on unrelated [EngineState] emissions.
     */
    fun merge(
        refs: List<RefView>,
        liveAgents: Map<String, AgentView>,
        macOnline: Boolean = true,
        sourceTargets: List<AgentRefs.Target>,
    ): Map<String, AgentRefRenderEntry> {
        if (sourceTargets.isEmpty() && refs.none { it.kind == "agent" }) return emptyMap()
        val activeAgents = if (macOnline) liveAgents else emptyMap()
        val result = linkedMapOf<String, AgentRefRenderEntry>()

        for (ref in refs) {
            if (ref.kind != "agent") continue
            val parsed = AgentRefs.parseKey(ref.id)
            val key = parsed?.key ?: ref.id
            val kind = ref.agentKind?.let(AgentRefs::normalizeKind)
                ?: parsed?.kind
                ?: ref.id.substringBefore(':').lowercase(Locale.ROOT)
            val idPrefix = parsed?.id ?: ref.id.substringAfter(':', "")
            result[key] = resolvePinnedRef(ref, kind, idPrefix, activeAgents)
        }

        for (target in sourceTargets) {
            if (target.key in result) continue
            result[target.key] = resolveUnpinnedTarget(target.kind, target.id, activeAgents)
        }

        return result
    }

    fun decideTap(entry: AgentRefRenderEntry?): AgentRefTapDecision = when {
        entry != null && entry.state != "gone" && !entry.ambiguous && !entry.resolvedId.isNullOrBlank() ->
            AgentRefTapDecision.OpenAgent(entry.resolvedId)
        entry?.ambiguous == true -> AgentRefTapDecision.Ambiguous
        else -> AgentRefTapDecision.Gone
    }

    private fun resolvePinnedRef(
        ref: RefView,
        kind: String,
        idPrefix: String,
        liveAgents: Map<String, AgentView>,
    ): AgentRefRenderEntry {
        // Ambiguous prefix resolution is fail-closed: never guess from a subset of live agents.
        if (ref.ambiguous) {
            return AgentRefRenderEntry(
                agentKind = kind,
                title = null,
                state = "gone",
                resolvedId = null,
                ambiguous = true,
            )
        }

        val pinnedResolvedId = ref.resolvedId?.trim()?.takeIf { it.isNotEmpty() }
        val pinnedTitle = ref.title?.trim()?.takeIf { it.isNotEmpty() }

        if (pinnedResolvedId != null) {
            val matched = liveAgents[pinnedResolvedId]
            return if (matched != null) {
                AgentRefRenderEntry(
                    agentKind = kind,
                    title = liveTitle(matched, fallback = pinnedTitle),
                    state = liveState(matched),
                    resolvedId = matched.key,
                    ambiguous = false,
                )
            } else {
                AgentRefRenderEntry(
                    agentKind = kind,
                    title = pinnedTitle,
                    state = "gone",
                    resolvedId = pinnedResolvedId,
                    ambiguous = false,
                )
            }
        }

        if (idPrefix.isNotEmpty() && liveAgents.isNotEmpty()) {
            val liveMatch = matchLiveByPrefix(kind, idPrefix, liveAgents)
            if (liveMatch != null) {
                return liveMatch.copy(
                    title = liveMatch.title ?: pinnedTitle.takeIf { !liveMatch.ambiguous },
                )
            }
        }

        return AgentRefRenderEntry(
            agentKind = kind,
            title = pinnedTitle,
            state = "gone",
            resolvedId = null,
            ambiguous = false,
        )
    }

    private fun resolveUnpinnedTarget(
        kind: String,
        idPrefix: String,
        liveAgents: Map<String, AgentView>,
    ): AgentRefRenderEntry {
        if (liveAgents.isNotEmpty()) {
            matchLiveByPrefix(kind, idPrefix, liveAgents)?.let { return it }
        }
        return AgentRefRenderEntry(
            agentKind = kind,
            title = null,
            state = "gone",
            resolvedId = null,
            ambiguous = false,
        )
    }

    private fun matchLiveByPrefix(
        kind: String,
        idPrefix: String,
        liveAgents: Map<String, AgentView>,
    ): AgentRefRenderEntry? {
        val exactKey = "$kind:$idPrefix"
        val exact = liveAgents[exactKey]
            ?: liveAgents.values.firstOrNull { agentKindMatches(it, kind) && it.sessionId == idPrefix }
        if (exact != null) {
            return AgentRefRenderEntry(
                agentKind = kind,
                title = liveTitle(exact, fallback = null),
                state = liveState(exact),
                resolvedId = exact.key,
                ambiguous = false,
            )
        }
        val matches = liveAgents.values.filter { agentKindMatches(it, kind) && it.sessionId.startsWith(idPrefix) }
        return when (matches.size) {
            0 -> null
            1 -> {
                val only = matches[0]
                AgentRefRenderEntry(
                    agentKind = kind,
                    title = liveTitle(only, fallback = null),
                    state = liveState(only),
                    resolvedId = only.key,
                    ambiguous = false,
                )
            }
            else -> AgentRefRenderEntry(
                agentKind = kind,
                title = null,
                state = "gone",
                resolvedId = null,
                ambiguous = true,
            )
        }
    }

    private fun agentKindMatches(agent: AgentView, kind: String): Boolean =
        (AgentRefs.normalizeKind(agent.kind) ?: agent.kind.lowercase(Locale.ROOT)) == kind

    private fun liveTitle(agent: AgentView, fallback: String?): String? =
        agent.title.trim().takeIf { it.isNotEmpty() }
            ?: agent.spawnLabel?.trim()?.takeIf { it.isNotEmpty() }
            ?: fallback?.trim()?.takeIf { it.isNotEmpty() }

    private fun liveState(agent: AgentView): String = when {
        agent.state == "ended" -> "ended"
        agent.state == "waiting" || !agent.waitingRequestId.isNullOrBlank() -> "waiting"
        agent.state == "idle" -> "idle"
        else -> "working"
    }
}
