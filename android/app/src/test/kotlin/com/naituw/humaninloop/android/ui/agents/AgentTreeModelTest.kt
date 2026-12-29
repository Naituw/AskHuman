package com.naituw.humaninloop.android.ui.agents

import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.CanInterject
import com.naituw.humaninloop.protocol.ProjectRef
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentTreeModelTest {
    private fun node(
        id: String,
        state: String = "idle",
        supervisor: String? = null,
        parent: String? = supervisor,
        host: String = "local",
        kind: String = "alpha",
        activity: Long = 1,
        cwd: String? = null,
        spawned: Boolean = false,
        silent: Boolean = false,
    ) = AgentNode(
        MacRuntimeState(host, host),
        AgentView(
            key = "$kind:$id", kind = kind, kindLabel = kind, sessionId = id, title = id,
            project = ProjectRef("/work/app", "app"), state = state, startedAt = 1, lastActivityAt = activity,
            activeElapsedSecs = 0uL, turnSteps = 0uL, canInterject = CanInterject(true), followed = false,
            supervisorSessionId = supervisor, parentSessionId = parent, spawnedByCollab = spawned,
            silent = silent, cwd = cwd,
        ),
    )

    private val AgentSection.folds get() = entries.mapNotNull { (it as? AgentSectionEntry.Disclosure)?.row }
    private val AgentSection.sessions get() = rows.map { it.agent.sessionId }

    @Test
    fun waitsAreWorkingUnlessWaitingForHumanOrEnded() {
        val idle = node("idle", activity = 100)
        val waits = listOf("waitingChildren", "parkedOnBackground", "waitingSupervisor", null).mapIndexed { i, reason ->
            val item = node("wait$i")
            item.copy(agent = item.agent.copy(quiescence = reason, waitingSupervisor = reason == null))
        }
        for (item in waits) {
            val agent = item.agent
            assertEquals("working", agent.effectivePhase)
            assertEquals(agent.quiescence == "waitingChildren", agent.isWaitingChildren)
            assertEquals(agent.quiescence == "parkedOnBackground", agent.isParkedOnBackground)
            assertEquals(!agent.isWaitingOnBackgroundWork, agent.isWaitingSupervisor)
            if (agent.isWaitingSupervisor) assertEquals(AgentCollabBadge.WAITING_SUPERVISOR, agent.collabBadge())
            for (state in listOf("waiting", "ended")) {
                val changed = agent.copy(state = state)
                assertFalse(changed.isWaitingOnBackgroundWork || changed.isWaitingSupervisor)
                assertEquals(state, changed.effectivePhase)
            }
        }
        val sections = groupAgentSections(waits + idle)
        assertEquals(listOf("working", "idle"), sections.map { it.id })
        assertEquals(listOf(4, 1), sections.map { it.count })
    }

    @Test
    fun endedCollabBadgesIgnoreStaleSupervisionAndRespectLabels() {
        val child = node("child", parent = "root", spawned = true).agent
        assertEquals(AgentCollabBadge.DETACHED, child.collabBadge())
        val supervised = child.copy(supervisorSessionId = "other")
        assertEquals(AgentCollabBadge.SUPERVISED, supervised.collabBadge())
        assertEquals(AgentCollabBadge.SILENT, supervised.copy(silent = true, waitingSupervisor = true).collabBadge())
        for (agent in listOf(child, supervised)) {
            val ended = agent.copy(state = "ended", waitingSupervisor = true)
            assertEquals(AgentCollabBadge.SUB_AGENT, ended.collabBadge())
            assertEquals(AgentCollabBadge.SUB_AGENT, ended.copy(spawnLabel = " ").collabBadge())
            assertNull(ended.copy(spawnLabel = "review").collabBadge())
        }
        assertNull(node("root").agent.collabBadge())
    }

    @Test
    fun mostUrgentMemberPlacesTreeAndOnlyMatchingSessionsCount() {
        val worker = node("worker", "working", "root", parent = "other", cwd = "/work/review")
        val items = listOf(
            node("root"), worker,
            node("question", "waiting", parent = "worker", silent = true, cwd = "/work/review"),
            node("ended", "ended", "other", parent = "worker", spawned = true, cwd = " "),
            node("detached", "working", parent = "root", spawned = true),
            node("other"), node("root", "ended", host = "remote"),
        )
        val sections = groupAgentSections(items)
        assertEquals(listOf("waiting", "working", "idle", "ended"), sections.map { it.id })
        assertEquals(listOf(1, 1, 1, 1), sections.map { it.count })
        assertEquals(listOf("root", "worker", "question"), sections.first().sessions)
        assertEquals(listOf("detached"), sections[1].sessions)
        assertEquals("remote", sections.last().rows.single().mac.macId)
        val fold = sections.first().folds.single()
        assertEquals(worker.id, fold.parentId)
        assertEquals(AgentFoldSummaryKind.ENDED_ONLY, fold.summaryKind)
        assertEquals(listOf(false), fold.ancestorGuides)
        val expanded = groupAgentSections(items, setOf(worker.id))
        assertEquals(sections.map { it.count }, expanded.map { it.count })
        val rows = expanded.first().rows
        assertEquals(listOf("root", "worker", "question", "ended"), expanded.first().sessions)
        assertEquals(listOf(0, 1, 2, 2), rows.map { it.depth })
        assertEquals(listOf(false, true, false, false), rows.map { it.isAdopted })
        assertEquals(listOf(null, "/work/review", null, "/work/app"), rows.map { it.childDirectory })
        assertEquals("review", childDirectoryBasename("C:\\work\\review\\"))
        assertEquals("app", childDirectoryBasename("/work/app//"))
        assertNull(childDirectoryBasename("/"))
        assertNull(childDirectoryBasename(null))
    }

    @Test
    fun hostScopedSessionIndexKeepsFirstInputAndSortsTreesByActivityThenId() {
        val first = node("root", kind = "z")
        val duplicate = node("root", "working", kind = "a")
        val items = listOf(
            first, duplicate, node("child", "working", "root", activity = 5),
            node("remote", "working", "root", host = "remote"), node("b", "working"), node("a", "working"),
        )
        val section = groupAgentSections(items).single()
        assertEquals(listOf("root", "child", "root", "a", "b", "remote"), section.sessions)
        assertEquals(listOf(0, 1, 0, 0, 0, 0), section.rows.map { it.depth })
        assertEquals("local|z:root", section.entries.first().id)
        assertEquals(AgentKey("local", "z:root"), section.rows.first().key)
    }

    @Test
    fun cyclesAndOverlongChainsPromoteToRoots() {
        val chain = (0..17).map { node("$it", supervisor = if (it == 0) null else "${it - 1}") }
        val items = chain + listOf(node("a", supervisor = "b"), node("b", supervisor = "a"), node("self", supervisor = "self"))
        val collapsed = groupAgentSections(items).single()
        assertEquals(listOf("0", "17", "a", "b", "self"), collapsed.sessions)
        assertEquals(items.size, collapsed.count)
        assertEquals(16, collapsed.folds.single().totalCount)
        assertEquals(AgentFoldSummaryKind.GENERIC, collapsed.folds.single().summaryKind)
        val expanded = groupAgentSections(items, setOf(chain.first().id)).single()
        assertEquals((0..16).toList() + listOf(0, 0, 0, 0), expanded.rows.map { it.depth })
        assertEquals(78f, AgentTreeMetrics.indentDp(expanded.rows[16].depth))
        assertEquals("17", expanded.sessions[17])
    }

    @Test
    fun activeLeafKeepsAncestorsAndIndependentFolds() {
        val root = node("root")
        val mid = node("mid", supervisor = "root")
        val items = listOf(
            root, mid, node("leaf", "working", "mid"), node("idle", supervisor = "mid"),
            node("nested", "ended", "idle"), node("ended", "ended", parent = "mid", spawned = true),
            node("sibling", supervisor = "root"),
        )
        val collapsed = groupAgentSections(items).single()
        assertEquals("working", collapsed.id)
        assertEquals(1, collapsed.count)
        assertEquals(listOf("root", "mid", "leaf"), collapsed.sessions)
        assertEquals(listOf(true, false, false), collapsed.rows.map { it.isLastSibling })
        assertEquals(listOf(mid.id, root.id), collapsed.folds.map { it.parentId })
        assertEquals(listOf(2, 1), collapsed.folds.map { it.depth })
        assertEquals(listOf(listOf(true), emptyList()), collapsed.folds.map { it.ancestorGuides })
        assertEquals(listOf(1, 1), collapsed.folds.map { it.idleCount })
        assertEquals(listOf(2, 0), collapsed.folds.map { it.endedCount })
        assertEquals(listOf(AgentFoldSummaryKind.MIXED, AgentFoldSummaryKind.IDLE_ONLY), collapsed.folds.map { it.summaryKind })
        assertTrue(collapsed.folds.all { it.isLastSibling && !it.isExpanded })

        val expanded = groupAgentSections(items, setOf(mid.id)).single()
        assertEquals(collapsed.count, expanded.count)
        assertEquals(listOf("root", "mid", "leaf", "idle", "nested", "ended"), expanded.sessions)
        assertEquals(listOf(0, 1, 2, 2, 3, 2), expanded.rows.map { it.depth })
        assertEquals(listOf(true, true), expanded.rows[4].ancestorGuides)
        assertEquals("fold::${mid.id}", expanded.entries[3].id)
        assertEquals(collapsed.entries.last(), expanded.entries.last())
        assertEquals(listOf(true, false), expanded.folds.map { it.isExpanded })
        assertEquals(listOf(false, true), expanded.folds.map { it.isLastSibling })
        assertEquals(expanded.entries.size, expanded.entries.map { it.id }.toSet().size)
    }

    @Test
    fun endedGenerationsRevealTogetherAndTrackChildStems() {
        val root = node("root", "ended", activity = 10)
        val items = listOf(
            root, node("child", "ended", parent = "root", spawned = true),
            node("leaf", "ended", parent = "child", spawned = true), node("solo", "ended"),
        )
        val collapsed = groupAgentSections(items).single()
        assertEquals(listOf("root", "solo"), collapsed.sessions)
        assertEquals(listOf(true, false), collapsed.rows.map { it.hasVisibleChildren })
        assertEquals(4, collapsed.count)
        val fold = collapsed.folds.single()
        assertEquals(2, fold.endedCount)
        assertEquals(AgentFoldSummaryKind.GENERIC, fold.summaryKind)
        val expanded = groupAgentSections(items, setOf(root.id)).single()
        assertEquals(collapsed.count, expanded.count)
        assertEquals(fold.id, expanded.folds.single().id)
        assertEquals(listOf("root", "child", "leaf", "solo"), expanded.sessions)
        assertEquals(listOf(true, true, false, false), expanded.rows.map { it.hasVisibleChildren })
    }

    @Test
    fun previewsPrioritizeNormalizedDistinctKindsThenFillInDisplayOrder() {
        fun preview(vararg kinds: String): List<String> {
            val children = kinds.mapIndexed { i, kind ->
                node("c$i", supervisor = "root", kind = kind, activity = 10L - i)
            }
            return groupAgentSections(children + node("root", "working")).single().folds.single().previewAgents
        }
        assertEquals(listOf(" A ", "b", "c"), preview(" A ", "a", "b", "c", "d"))
        assertEquals(listOf("A", "B", " a "), preview("A", " a ", "A", "B"))
        assertEquals(listOf("a", "a", "a"), preview("a", "a", "a", "a", "a"))
        assertEquals(listOf("a"), preview("a"))
        assertEquals(listOf("a", "a"), preview("a", "a"))
        val items = listOf(
            node("root", "working"), node("child", supervisor = "root", kind = "z"),
            node("leaf", supervisor = "child", kind = "a"),
        )
        assertEquals(listOf("z", "a"), groupAgentSections(items).single().folds.single().previewAgents)
    }

    @Test
    fun stemsAlignAndCappedRailsContinueForDescendantsOrLaterSiblings() = with(AgentTreeMetrics) {
        assertEquals(29f, SESSION_ELBOW_Y_DP)
        assertEquals(46.5f, PARENT_STEM_START_Y_DP)
        assertEquals(60f, SESSION_DIVIDER_BASE_DP)
        for (depth in 0..2) {
            assertEquals(parentStemXDp(depth), ownRailXDp(depth + 1))
            assertTrue(drawsChildStem(depth, true))
            assertFalse(drawsChildStem(depth, false))
            assertFalse(continuesDown(depth, emptyList(), true, true))
        }
        for (depth in 3..16) {
            assertEquals(78f, indentDp(depth))
            assertEquals(84f, ownRailXDp(depth))
            assertFalse(drawsChildStem(depth, true))
            assertTrue(continuesDown(depth, emptyList(), true, true))
        }
        assertTrue(continuesDown(1, emptyList(), false, false))
        assertTrue(continuesDown(4, listOf(false, false, true), true, false))
        assertTrue(continuesDown(5, listOf(false, false, false, true), true, false))
        assertFalse(continuesDown(4, listOf(true, true, false), true, false))
    }

    @Test
    fun dividersClearEveryRailAcrossCollapsedAndExpandedSeams() = with(AgentTreeMetrics) {
        val items = listOf(
            node("root", "working"), node("a", "working", "root"), node("b", "working", "a"),
            node("c", "working", "b"), node("d", "working", "c"), node("e", "working", "d"),
            node("f", supervisor = "b"), node("g", supervisor = "f"), node("h", supervisor = "root"),
            node("solo", "working"),
        )
        for (expanded in listOf(emptySet(), items.map { it.id }.toSet())) {
            val section = groupAgentSections(items, expanded).single()
            assertEquals(setOf("root", "a", "b", "c", "d") + if (expanded.isEmpty()) emptySet() else setOf("f"),
                section.rows.filter { it.hasVisibleChildren }.map { it.agent.sessionId }.toSet())
            for ((previous, current) in section.entries.zipWithNext()) {
                val rails = mutableSetOf<Float>()
                fun guidesOf(entry: AgentSectionEntry) = when (entry) {
                    is AgentSectionEntry.Session -> entry.row.ancestorGuides
                    is AgentSectionEntry.Disclosure -> entry.row.ancestorGuides
                }
                fun isLastOf(entry: AgentSectionEntry) = when (entry) {
                    is AgentSectionEntry.Session -> entry.row.isLastSibling
                    is AgentSectionEntry.Disclosure -> entry.row.isLastSibling
                }
                fun addGuides(entry: AgentSectionEntry) {
                    guidesOf(entry).take(2).forEachIndexed { i, show -> if (show) rails += railXDp(i) }
                }
                addGuides(previous)
                addGuides(current)
                if (current.depth > 0) rails += ownRailXDp(current.depth)
                val children = (previous as? AgentSectionEntry.Session)?.row?.hasVisibleChildren == true
                if (drawsChildStem(previous.depth, children)) rails += parentStemXDp(previous.depth)
                if (previous.depth > 0 && continuesDown(previous.depth, guidesOf(previous), isLastOf(previous), children)) {
                    rails += ownRailXDp(previous.depth)
                }
                for (rail in rails) {
                    assertTrue("${previous.id} to ${current.id} at $rail", dividerLeadingInsetDp(current) > rail)
                }
            }
        }
    }
}
