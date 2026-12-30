package com.naituw.humaninloop.android.ui.request

import com.naituw.humaninloop.android.webview.AgentRefRenderEntry
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.CanInterject
import com.naituw.humaninloop.protocol.ProjectRef
import com.naituw.humaninloop.protocol.RefView
import org.junit.Assert.assertEquals
import org.junit.Test

class AgentRefResolverTest {
    private fun agent(
        kind: String,
        sessionId: String,
        title: String,
        state: String,
        spawnLabel: String? = null,
        waitingRequestId: String? = null,
    ) = AgentView(
        key = "$kind:$sessionId",
        kind = kind,
        kindLabel = kind,
        sessionId = sessionId,
        title = title,
        project = ProjectRef("p", "SampleApp"),
        state = state,
        startedAt = 1_000L,
        lastActivityAt = 2_000L,
        activeElapsedSecs = 10u,
        turnSteps = 2u,
        canInterject = CanInterject(true),
        followed = false,
        waitingRequestId = waitingRequestId,
        spawnLabel = spawnLabel,
    )

    @Test
    fun liveAgentMatchedByPinnedResolvedIdOverridesTitleAndState() {
        val fullKey = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b"
        val refs = listOf(
            RefView("todo", "t1", "pending", project = "p"),
            RefView(
                kind = "agent",
                id = "codex:0195a1b2-3c4d-7e8f",
                state = "working",
                resolvedId = fullKey,
                agentKind = "codex",
                title = "Old title",
            ),
        )
        val live = mapOf(
            fullKey to agent("codex", "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b", "Latest live title", "idle"),
        )

        val merged = AgentRefResolver.merge(refs, live, macOnline = true)
        assertEquals(
            mapOf(
                "codex:0195a1b2-3c4d-7e8f" to AgentRefRenderEntry(
                    agentKind = "codex",
                    title = "Latest live title",
                    state = "idle",
                    resolvedId = fullKey,
                    ambiguous = false,
                ),
            ),
            merged,
        )
    }

    @Test
    fun titleFallsBackFromBlankLiveTitleToSpawnLabelThenPinnedTitle() {
        val keyA = "claude:aaaa1111"
        val keyB = "claude:bbbb2222"
        val refs = listOf(
            RefView("agent", "claude:aaaa", "working", resolvedId = keyA, agentKind = "claude", title = "Pinned A"),
            RefView("agent", "claude:bbbb", "working", resolvedId = keyB, agentKind = "claude", title = "Pinned B"),
        )
        val live = mapOf(
            keyA to agent("claude", "aaaa1111", "   ", "working", spawnLabel = "Worker Alpha"),
            keyB to agent("claude", "bbbb2222", "", "ended", spawnLabel = "  "),
        )

        val merged = AgentRefResolver.merge(refs, live, macOnline = true)
        assertEquals("Worker Alpha", merged.getValue("claude:aaaa").title)
        assertEquals("working", merged.getValue("claude:aaaa").state)
        assertEquals("Pinned B", merged.getValue("claude:bbbb").title)
        assertEquals("ended", merged.getValue("claude:bbbb").state)
    }

    @Test
    fun offlineMacAndEvictedPinnedAgentFallBackToGoneWithPinnedMetadata() {
        val fullKey = "codex:abcd1111"
        val refs = listOf(
            RefView("agent", "codex:abcd", "working", resolvedId = fullKey, agentKind = "codex", title = "Pinned title"),
        )
        // Offline Mac must ignore stale cached live agents.
        val staleLive = mapOf(fullKey to agent("codex", "abcd1111", "Stale live", "working"))
        val offlineMerged = AgentRefResolver.merge(refs, staleLive, macOnline = false)
        assertEquals(
            AgentRefRenderEntry("codex", "Pinned title", "gone", fullKey, ambiguous = false),
            offlineMerged.getValue("codex:abcd"),
        )

        // When pinned session was evicted, a different live session sharing the prefix must NOT hijack it.
        val collidingLive = mapOf("codex:abcd2222" to agent("codex", "abcd2222", "Other session", "working"))
        val evictedMerged = AgentRefResolver.merge(refs, collidingLive, macOnline = true)
        assertEquals(
            AgentRefRenderEntry("codex", "Pinned title", "gone", fullKey, ambiguous = false),
            evictedMerged.getValue("codex:abcd"),
        )
    }

    @Test
    fun unpinnedPrefixMatchesUniquelyFailsClosedOnAmbiguityAndPrefersExactMatch() {
        val refs = listOf(
            RefView("agent", "claude:uniq", "gone", agentKind = "claude"),
            RefView("agent", "claude:coll", "gone", agentKind = "claude"),
            RefView("agent", "claude:exact", "gone", agentKind = "claude"),
        )
        val live = listOf(
            agent("claude", "uniq9999", "Unique session", "working", waitingRequestId = "req-1"),
            agent("codex", "uniq8888", "Different kind", "working"),
            agent("claude", "coll1111", "Collision 1", "working"),
            agent("claude", "coll2222", "Collision 2", "idle"),
            agent("claude", "exact", "Exact match", "idle"),
            agent("claude", "exact9999", "Longer prefix", "working"),
        ).associateBy { it.key }

        val merged = AgentRefResolver.merge(refs, live, macOnline = true)
        assertEquals(
            AgentRefRenderEntry("claude", "Unique session", "waiting", "claude:uniq9999", ambiguous = false),
            merged.getValue("claude:uniq"),
        )
        assertEquals(
            AgentRefRenderEntry("claude", null, "gone", null, ambiguous = true),
            merged.getValue("claude:coll"),
        )
        assertEquals(
            AgentRefRenderEntry("claude", "Exact match", "idle", "claude:exact", ambiguous = false),
            merged.getValue("claude:exact"),
        )
    }

    @Test
    fun pinnedAmbiguousRefRemainsFailClosedEvenIfOnlyOneLiveAgentMatches() {
        val refs = listOf(
            RefView("agent", "claude:abcd", "gone", agentKind = "claude", ambiguous = true),
        )
        val live = mapOf(
            "claude:abcd1111" to agent("claude", "abcd1111", "Surviving session", "working"),
        )

        val merged = AgentRefResolver.merge(refs, live, macOnline = true)
        assertEquals(
            AgentRefRenderEntry("claude", null, "gone", null, ambiguous = true),
            merged.getValue("claude:abcd"),
        )
    }

    @Test
    fun sourceLinksWithoutSidecarResolveAgainstLiveAgents() {
        val source = "See [Build](askhuman://agent/claude:build) and [Missing](askhuman://agent/pi:9999)"
        val live = mapOf(
            "claude:build" to agent("claude", "build", "Verify offline cache", "working"),
        )
        val merged = AgentRefResolver.merge(emptyList(), live, macOnline = true, source = source)
        assertEquals(
            AgentRefRenderEntry("claude", "Verify offline cache", "working", "claude:build", ambiguous = false),
            merged.getValue("claude:build"),
        )
        assertEquals(
            AgentRefRenderEntry("pi", null, "gone", null, ambiguous = false),
            merged.getValue("pi:9999"),
        )
    }

    @Test
    fun tapDecisionsAllowActiveAndEndedAndBlockGoneOrAmbiguous() {
        assertEquals(
            AgentRefTapDecision.OpenAgent("codex:1234"),
            AgentRefResolver.decideTap(AgentRefRenderEntry("codex", "Active", "working", "codex:1234")),
        )
        assertEquals(
            AgentRefTapDecision.OpenAgent("codex:1234"),
            AgentRefResolver.decideTap(AgentRefRenderEntry("codex", "Done", "ended", "codex:1234")),
        )
        assertEquals(
            AgentRefTapDecision.Gone,
            AgentRefResolver.decideTap(AgentRefRenderEntry("codex", "Old", "gone", "codex:1234")),
        )
        assertEquals(
            AgentRefTapDecision.Gone,
            AgentRefResolver.decideTap(AgentRefRenderEntry("codex", "No id", "working", null)),
        )
        assertEquals(
            AgentRefTapDecision.Ambiguous,
            AgentRefResolver.decideTap(AgentRefRenderEntry("claude", null, "gone", null, ambiguous = true)),
        )
        assertEquals(AgentRefTapDecision.Gone, AgentRefResolver.decideTap(null))
    }

    @Test
    fun shortCircuitsWhenNeitherSidecarsNorPreparsedSourceTargetsContainAgentRefs() {
        val todoOnly = listOf(RefView("todo", "t1", "pending", project = "p"))
        val live = mapOf("claude:build" to agent("claude", "build", "Build", "working"))
        assertEquals(emptyMap<String, AgentRefRenderEntry>(), AgentRefResolver.merge(todoOnly, live, macOnline = true, sourceTargets = emptyList()))
    }
}
