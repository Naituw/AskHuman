package com.naituw.humaninloop.android.ui.agents

import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.AgentView

internal const val AGENT_TREE_MAX_GRAPH_DEPTH = 16
internal const val AGENT_TREE_MAX_VISUAL_DEPTH = 3
internal const val AGENT_FOLD_PREVIEW_LIMIT = 3
internal val AGENT_SECTION_ORDER = listOf("waiting", "working", "idle", "ended")

internal val AgentView.isEnded: Boolean get() = state == "ended"
internal val AgentView.isEndedCollabChild: Boolean
    get() = isEnded && spawnedByCollab && !parentSessionId.isNullOrBlank()

internal val AgentView.isWaitingSupervisor: Boolean
    get() = state != "ended" && state != "waiting" && (waitingSupervisor || quiescence == "waitingSupervisor")

internal val AgentView.isWaitingChildren: Boolean
    get() = state != "ended" && state != "waiting" && quiescence == "waitingChildren"

internal val AgentView.isParkedOnBackground: Boolean
    get() = state != "ended" && state != "waiting" && quiescence == "parkedOnBackground"

internal val AgentView.isWaitingOnBackgroundWork: Boolean
    get() = isWaitingChildren || isParkedOnBackground

internal val AgentView.effectivePhase: String
    get() = when (state) {
        "ended", "waiting", "working" -> state
        else -> if (isWaitingOnBackgroundWork || isWaitingSupervisor) "working" else "idle"
    }

internal enum class AgentCollabBadge { SILENT, WAITING_SUPERVISOR, SUPERVISED, DETACHED, SUB_AGENT }

internal fun AgentView.collabBadge(): AgentCollabBadge? = when {
    silent -> AgentCollabBadge.SILENT
    isWaitingSupervisor -> AgentCollabBadge.WAITING_SUPERVISOR
    isEndedCollabChild -> if (spawnLabel.isNullOrBlank()) AgentCollabBadge.SUB_AGENT else null
    !supervisorSessionId.isNullOrBlank() -> AgentCollabBadge.SUPERVISED
    !parentSessionId.isNullOrBlank() -> AgentCollabBadge.DETACHED
    else -> null
}

internal enum class AgentFoldSummaryKind { GENERIC, IDLE_ONLY, ENDED_ONLY, MIXED }

internal fun agentNodeId(macId: String, keyOrSession: String): String = "$macId|$keyOrSession"

internal data class AgentNode(val mac: MacRuntimeState, val agent: AgentView) {
    val id = agentNodeId(mac.macId, agent.key)
    val sessionKey = agentNodeId(mac.macId, agent.sessionId)
}

internal data class AgentTreeRow(
    val mac: MacRuntimeState,
    val agent: AgentView,
    val depth: Int,
    val ancestorGuides: List<Boolean>,
    val isLastSibling: Boolean,
    val isAdopted: Boolean,
    val hasVisibleChildren: Boolean,
    val childDirectory: String?,
) {
    val id = agentNodeId(mac.macId, agent.key)
    val key = AgentKey(mac.macId, agent.key)
}

internal data class AgentFoldRow(
    val parentId: String,
    val sectionId: String,
    val depth: Int,
    val ancestorGuides: List<Boolean>,
    val isLastSibling: Boolean,
    val idleCount: Int,
    val endedCount: Int,
    val isExpanded: Boolean,
    val previewAgents: List<String>,
) {
    val id = "fold::$parentId"
    val totalCount = idleCount + endedCount
    val summaryKind = when {
        sectionId == "ended" || (sectionId == "idle" && endedCount == 0) -> AgentFoldSummaryKind.GENERIC
        endedCount == 0 -> AgentFoldSummaryKind.IDLE_ONLY
        idleCount == 0 -> AgentFoldSummaryKind.ENDED_ONLY
        else -> AgentFoldSummaryKind.MIXED
    }
}

internal sealed interface AgentSectionEntry {
    val id: String
    val depth: Int

    data class Session(val row: AgentTreeRow) : AgentSectionEntry {
        override val id get() = row.id
        override val depth get() = row.depth
    }

    data class Disclosure(val row: AgentFoldRow) : AgentSectionEntry {
        override val id get() = row.id
        override val depth get() = row.depth
    }
}

internal data class AgentSection(val id: String, val entries: List<AgentSectionEntry>, val count: Int) {
    val rows: List<AgentTreeRow> get() = entries.mapNotNull { (it as? AgentSectionEntry.Session)?.row }
}

private val AgentView.directory get() = cwd?.takeIf { it.isNotBlank() } ?: project.key

internal fun childDirectoryBasename(childDirectory: String?): String? =
    childDirectory?.split('/', '\\')?.lastOrNull { it.isNotEmpty() }

internal fun groupAgentSections(
    items: List<AgentNode>,
    expandedFolds: Set<String> = emptySet(),
): List<AgentSection> {
    val bySession = mutableMapOf<String, AgentNode>()
    for (item in items) bySession.putIfAbsent(item.sessionKey, item)

    fun parentOf(item: AgentNode): AgentNode? {
        val agent = item.agent
        val session = when {
            agent.isEndedCollabChild -> agent.parentSessionId
            !agent.supervisorSessionId.isNullOrBlank() -> agent.supervisorSessionId
            agent.silent -> agent.parentSessionId
            else -> null
        }
        if (session.isNullOrBlank()) return null
        return bySession[agentNodeId(item.mac.macId, session)]
    }

    // The first member in urgency order determines the whole tree's section and position.
    val order = compareBy<AgentNode> { AGENT_SECTION_ORDER.indexOf(it.agent.effectivePhase) }
        .thenByDescending { it.agent.lastActivityAt }
        .thenBy { it.id }
    val roots = mutableMapOf<String, MutableList<AgentNode>>()
    val children = mutableMapOf<String, MutableList<AgentNode>>()
    val seen = mutableSetOf<String>()
    for (item in items.sortedWith(order)) {
        val direct = parentOf(item)
        var next = direct
        var root = item
        var depth = 0
        while (next != null) {
            if (next.id == item.id || depth >= AGENT_TREE_MAX_GRAPH_DEPTH) {
                root = item
                break
            }
            root = next
            next = parentOf(root)
            depth++
        }
        if (direct != null && root.id != item.id) children.getOrPut(direct.id) { mutableListOf() }.add(item)
        if (seen.add(root.id)) roots.getOrPut(item.agent.effectivePhase) { mutableListOf() }.add(root)
    }

    return AGENT_SECTION_ORDER.mapNotNull { sectionId ->
        val group = roots[sectionId] ?: return@mapNotNull null
        var count = 0
        val inactive = mutableSetOf<String>()
        fun index(item: AgentNode) {
            val phase = item.agent.effectivePhase
            if (phase == sectionId) count++
            val nested = children[item.id].orEmpty()
            nested.forEach(::index)
            if ((phase == "idle" || phase == "ended") && nested.all { it.id in inactive }) {
                inactive.add(item.id)
            }
        }

        val entries = mutableListOf<AgentSectionEntry>()
        fun emit(item: AgentNode, parent: AgentNode?, guides: List<Boolean>, last: Boolean, revealAll: Boolean) {
            val nested = children[item.id].orEmpty()
            val (folded, visible) = nested.partition { !revealAll && it.id in inactive }
            val parentCwd = parent?.agent?.directory
            entries += AgentSectionEntry.Session(
                AgentTreeRow(
                    item.mac, item.agent, depth = if (parent == null) 0 else guides.size + 1,
                    ancestorGuides = guides, isLastSibling = last,
                    isAdopted = parent != null && parent.agent.sessionId != item.agent.parentSessionId,
                    hasVisibleChildren = nested.isNotEmpty(),
                    childDirectory = item.agent.directory.takeIf {
                        it.isNotBlank() && !parentCwd.isNullOrBlank() && it != parentCwd
                    },
                ),
            )
            if (nested.isEmpty()) return
            val next = if (parent == null) emptyList() else guides + !last
            visible.forEachIndexed { i, child ->
                emit(child, item, next, i == visible.lastIndex && folded.isEmpty(), revealAll)
            }
            if (folded.isEmpty()) return

            val expanded = item.id in expandedFolds
            var idle = 0
            var ended = 0
            val kinds = mutableSetOf<String>()
            val distinct = mutableListOf<String>()
            val repeats = mutableListOf<String>()
            fun collect(node: AgentNode) {
                if (node.agent.isEnded) ended++ else idle++
                if (distinct.size < AGENT_FOLD_PREVIEW_LIMIT) {
                    val kind = node.agent.kind
                    if (kinds.add(kind.trim().lowercase())) distinct += kind
                    else if (repeats.size < AGENT_FOLD_PREVIEW_LIMIT - 1) repeats += kind
                }
                children[node.id].orEmpty().forEach(::collect)
            }
            folded.forEach(::collect)
            entries += AgentSectionEntry.Disclosure(
                AgentFoldRow(
                    item.id, sectionId, next.size + 1, next, isLastSibling = !expanded,
                    idleCount = idle, endedCount = ended, isExpanded = expanded,
                    previewAgents = (distinct + repeats).take(AGENT_FOLD_PREVIEW_LIMIT),
                ),
            )
            if (expanded) folded.forEachIndexed { i, child ->
                emit(child, item, next, i == folded.lastIndex, revealAll = true)
            }
        }
        for (root in group) {
            index(root)
            emit(root, null, emptyList(), last = true, revealAll = false)
        }
        AgentSection(sectionId, entries, count)
    }
}

internal object AgentTreeMetrics {
    const val ROW_START_DP = 14f
    const val ROW_VERTICAL_PADDING_DP = 11f
    const val AVATAR_SIZE_DP = 36f
    const val AVATAR_TEXT_GAP_DP = 10f
    const val STEM_OFFSET_DP = AVATAR_SIZE_DP / 2f
    const val INDENT_STEP_DP = STEM_OFFSET_DP + 8f
    const val SESSION_ELBOW_Y_DP = ROW_VERTICAL_PADDING_DP + AVATAR_SIZE_DP / 2f
    const val PARENT_STEM_START_Y_DP = ROW_VERTICAL_PADDING_DP + AVATAR_SIZE_DP - 0.5f
    const val SESSION_DIVIDER_BASE_DP = ROW_START_DP + AVATAR_SIZE_DP + AVATAR_TEXT_GAP_DP
    const val FOLD_DIVIDER_CONTENT_OFFSET_DP = 18f

    // All horizontal rail and divider coordinates are in row-absolute dp from the row's leading edge.
    fun indentDp(depth: Int) = depth.coerceIn(0, AGENT_TREE_MAX_VISUAL_DEPTH) * INDENT_STEP_DP
    fun contentStartXDp(depth: Int) = ROW_START_DP + indentDp(depth)
    fun railXDp(slotIndex: Int) = ROW_START_DP + slotIndex * INDENT_STEP_DP + STEM_OFFSET_DP
    fun ownRailXDp(depth: Int) = railXDp(depth.coerceIn(1, AGENT_TREE_MAX_VISUAL_DEPTH) - 1)
    fun parentStemXDp(depth: Int) = contentStartXDp(depth) + STEM_OFFSET_DP
    fun drawsChildStem(depth: Int, hasVisibleChildren: Boolean) =
        hasVisibleChildren && depth < AGENT_TREE_MAX_VISUAL_DEPTH

    fun continuesDown(
        depth: Int,
        ancestorGuides: List<Boolean>,
        isLastSibling: Boolean,
        hasVisibleChildren: Boolean,
    ) = !isLastSibling || (hasVisibleChildren && depth >= AGENT_TREE_MAX_VISUAL_DEPTH) ||
        (depth > AGENT_TREE_MAX_VISUAL_DEPTH && ancestorGuides.drop(AGENT_TREE_MAX_VISUAL_DEPTH - 1).any { it })

    fun dividerLeadingInsetDp(entry: AgentSectionEntry) = indentDp(entry.depth) + when (entry) {
        is AgentSectionEntry.Session -> SESSION_DIVIDER_BASE_DP
        is AgentSectionEntry.Disclosure -> ROW_START_DP + FOLD_DIVIDER_CONTENT_OFFSET_DP
    }
}
