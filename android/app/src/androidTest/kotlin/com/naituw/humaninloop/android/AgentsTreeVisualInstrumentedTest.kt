package com.naituw.humaninloop.android

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performScrollToNode
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.naituw.humaninloop.android.ui.agents.AgentsScreen
import com.naituw.humaninloop.android.ui.theme.AskHumanTheme
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.mock.MockScenarios
import com.naituw.humaninloop.protocol.AgentView
import com.naituw.humaninloop.protocol.CanInterject
import com.naituw.humaninloop.protocol.MarkEntry
import com.naituw.humaninloop.protocol.ProjectRef
import com.naituw.humaninloop.transport.MqttTransportVia
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.FileOutputStream
import java.util.Locale

/**
 * Verifies parent-child tree rendering, Option A+ fold toggling, collateral bug fixes,
 * and captures EN/ZH light/dark collapsed/expanded screenshots on device/emulator.
 */
@RunWith(AndroidJUnit4::class)
class AgentsTreeVisualInstrumentedTest {
    @get:Rule
    val composeRule = createComposeRule()

    private val macId = MockScenarios.STUDIO
    private val project = ProjectRef("/work/sample", "SampleApp")

    private fun agent(
        kind: String,
        sessionId: String,
        title: String,
        state: String,
        lastActivityAt: Long,
        parent: String? = null,
        supervisor: String? = null,
        spawned: Boolean = false,
        spawnLabel: String? = null,
        silent: Boolean = false,
        waitingSupervisor: Boolean = false,
        quiescence: String? = null,
        cwd: String? = null,
        currentTool: String? = null,
    ): AgentView {
        val kindLabel = when (kind) {
            "codex" -> "Codex"
            "claude" -> "Claude"
            "cursor" -> "Cursor"
            "antigravity" -> "Antigravity"
            "grok" -> "Grok"
            "dsh" -> "DeepSeek"
            "pi" -> "Pi"
            else -> kind
        }
        return AgentView(
            key = "$kind:$sessionId",
            kind = kind,
            kindLabel = kindLabel,
            sessionId = sessionId,
            title = title,
            project = project,
            state = state,
            startedAt = lastActivityAt - 600_000L,
            lastActivityAt = lastActivityAt,
            activeElapsedSecs = 120uL,
            turnSteps = if (state == "working") 9uL else 0uL,
            canInterject = CanInterject(state != "ended"),
            followed = sessionId == "lead-main",
            currentTool = currentTool,
            parentSessionId = parent,
            spawnLabel = spawnLabel,
            supervisorSessionId = supervisor,
            waitingSupervisor = waitingSupervisor,
            silent = silent,
            cwd = cwd,
            spawnedByCollab = spawned,
            quiescence = quiescence,
        )
    }

    private fun showcaseState(): EngineState {
        val now = 1_760_000_000_000L
        val lead = agent(
            kind = "antigravity",
            sessionId = "lead-main",
            title = "Ship Agents tree parity",
            state = "idle",
            lastActivityAt = now - 5_000L,
            quiescence = "waitingChildren",
        )
        val activeApi = agent(
            kind = "codex",
            sessionId = "track-api",
            title = "Update tree model",
            state = "working",
            lastActivityAt = now - 10_000L,
            parent = "lead-main",
            supervisor = "lead-main",
            spawned = true,
            spawnLabel = "Model",
            cwd = "/work/sample-tree",
            currentTool = "Edit: AgentTreeModel.kt",
        )
        val waitingSup = agent(
            kind = "claude",
            sessionId = "adopted-audit",
            title = "Verify adopted edge",
            state = "idle",
            lastActivityAt = now - 20_000L,
            parent = "other-root",
            supervisor = "lead-main",
            spawned = true,
            spawnLabel = "Audit",
            waitingSupervisor = true,
        )
        val foldIdle1 = agent(
            kind = "codex",
            sessionId = "sub-ios",
            title = "Review iOS layout",
            state = "idle",
            lastActivityAt = now - 60_000L,
            parent = "lead-main",
            supervisor = "lead-main",
            spawned = true,
            spawnLabel = "iOS",
        )
        val foldIdle2 = agent(
            kind = "antigravity",
            sessionId = "sub-android",
            title = "Polish tree guides",
            state = "idle",
            lastActivityAt = now - 120_000L,
            parent = "lead-main",
            supervisor = "lead-main",
            spawned = true,
            spawnLabel = "Android",
        )
        val foldIdle3 = agent(
            kind = "claude",
            sessionId = "sub-desktop",
            title = "Check desktop icons",
            state = "idle",
            lastActivityAt = now - 180_000L,
            parent = "lead-main",
            supervisor = "lead-main",
            spawned = true,
            spawnLabel = "Desktop",
        )
        val foldEndedLabeled = agent(
            kind = "cursor",
            sessionId = "sub-ui",
            title = "Capture visual diff",
            state = "ended",
            lastActivityAt = now - 240_000L,
            parent = "lead-main",
            supervisor = null,
            spawned = true,
            spawnLabel = "Visual",
        )
        val foldEndedUnnamed = agent(
            kind = "grok",
            sessionId = "sub-lint",
            title = "Run hygiene checks",
            state = "ended",
            lastActivityAt = now - 300_000L,
            parent = "lead-main",
            supervisor = null,
            spawned = true,
        )

        val pastRoot = agent(
            kind = "antigravity",
            sessionId = "past-sprint",
            title = "Sprint review",
            state = "idle",
            lastActivityAt = now - 3_600_000L,
        )
        val pastChild1 = agent(
            kind = "codex",
            sessionId = "past-fixes",
            title = "Summarize fixes",
            state = "idle",
            lastActivityAt = now - 3_700_000L,
            parent = "past-sprint",
            supervisor = "past-sprint",
            spawned = true,
            spawnLabel = "Fixes",
        )
        val pastChild2 = agent(
            kind = "antigravity",
            sessionId = "past-metrics",
            title = "Compare build times",
            state = "idle",
            lastActivityAt = now - 3_800_000L,
            parent = "past-sprint",
            supervisor = "past-sprint",
            spawned = true,
            spawnLabel = "Metrics",
        )
        val pastChild3 = agent(
            kind = "codex",
            sessionId = "past-notes",
            title = "Archive sprint notes",
            state = "idle",
            lastActivityAt = now - 3_900_000L,
            parent = "past-sprint",
            supervisor = "past-sprint",
            spawned = true,
            spawnLabel = "Notes",
        )

        val endedRoot = agent(
            kind = "dsh",
            sessionId = "ended-release",
            title = "Release verification",
            state = "ended",
            lastActivityAt = now - 7_200_000L,
        )
        val endedChild1 = agent(
            kind = "pi",
            sessionId = "ended-smoke",
            title = "Smoke test build",
            state = "ended",
            lastActivityAt = now - 7_300_000L,
            parent = "ended-release",
            spawned = true,
            spawnLabel = "Smoke",
        )
        val endedChild2 = agent(
            kind = "claude",
            sessionId = "ended-nested",
            title = "Verify checksums",
            state = "ended",
            lastActivityAt = now - 7_400_000L,
            parent = "ended-smoke",
            spawned = true,
        )

        val allAgents = listOf(
            lead, activeApi, waitingSup, foldIdle1, foldIdle2, foldIdle3, foldEndedLabeled, foldEndedUnnamed,
            pastRoot, pastChild1, pastChild2, pastChild3,
            endedRoot, endedChild1, endedChild2,
        ).associateBy { it.key }

        val mark = MarkEntry(lead.key, "i:rocket", "indigo", now.toULong(), "Track A1")
        val mac = MacRuntimeState(
            macId = macId,
            name = "Design Studio",
            icon = "mac-studio",
            online = true,
            epoch = "visual",
            caps = MockScenarios.caps,
            marks = mapOf(lead.key to mark),
            fullSynced = true,
        )
        return EngineState(
            connection = ConnectionState.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK),
            foreground = true,
            macs = mapOf(macId to mac),
            agents = mapOf(macId to allAgents),
        )
    }

    private fun saveScreenshot(fileName: String) {
        composeRule.waitForIdle()
        val bitmap = composeRule.onRoot().captureToImage().asAndroidBitmap()
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        val outputArg = InstrumentationRegistry.getArguments().getString("additionalTestOutputDir")
        val dir = if (!outputArg.isNullOrBlank()) {
            File(outputArg, "agents-tree-visuals")
        } else {
            File(ctx.cacheDir, "agents-tree-visuals")
        }
        dir.mkdirs()
        FileOutputStream(File(dir, "$fileName.png")).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
    }

    @Test
    fun captureAndVerifyTreeFoldingAcrossLocalesAndThemes() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        val treeState = showcaseState()
        var currentLocale by mutableStateOf(Locale.US)
        var darkTheme by mutableStateOf(false)

        composeRule.setContent {
            val base = LocalContext.current
            val localizedContext = remember(base, currentLocale) {
                val config = Configuration(base.resources.configuration).apply { setLocale(currentLocale) }
                base.createConfigurationContext(config)
            }
            CompositionLocalProvider(
                LocalContext provides localizedContext,
                LocalConfiguration provides localizedContext.resources.configuration,
            ) {
                AskHumanTheme(darkTheme = darkTheme) {
                    AgentsScreen(
                        controller = controller,
                        state = treeState,
                        onSelectAgent = {},
                        onOpenRequest = {},
                        onEditSessionMark = { _, _, _ -> },
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
        }

        val leadFoldTag = "agent-fold-$macId|antigravity:lead-main"
        val pastFoldTag = "agent-fold-$macId|antigravity:past-sprint"

        // 1. EN Light — Collapsed
        composeRule.onNodeWithText("Ship Agents tree parity").assertIsDisplayed()
        composeRule.onNodeWithText("Update tree model").assertIsDisplayed()
        composeRule.onNodeWithText("Verify adopted edge").assertIsDisplayed()
        composeRule.onNodeWithText("Waiting for supervisor").assertIsDisplayed()
        composeRule.onNodeWithText("5 sub-sessions (3 idle, 2 ended)").assertIsDisplayed()
        composeRule.onNodeWithText("3 sub-sessions").assertIsDisplayed()
        assertTrue(composeRule.onAllNodesWithText("Review iOS layout").fetchSemanticsNodes().isEmpty())
        saveScreenshot("en-light-collapsed")

        // 2. EN Dark — Collapsed
        darkTheme = true
        saveScreenshot("en-dark-collapsed")

        // 3. EN Light — Expand active tree's fold row in place
        darkTheme = false
        composeRule.onNodeWithTag(leadFoldTag).performClick()
        composeRule.onNodeWithText("Review iOS layout").assertIsDisplayed()
        composeRule.onNodeWithTag("agents_list").performScrollToNode(hasText("Capture visual diff"))
        composeRule.onNodeWithText("Capture visual diff").assertIsDisplayed()
        composeRule.onNodeWithTag("agents_list").performScrollToNode(hasText("Run hygiene checks"))
        composeRule.onNodeWithText("Run hygiene checks").assertIsDisplayed()
        // Collateral bug check: ended collab children must never be mislabeled as Detached.
        assertTrue(composeRule.onAllNodesWithText("Detached").fetchSemanticsNodes().isEmpty())
        composeRule.onNodeWithTag("agents_list").performScrollToIndex(0)
        saveScreenshot("en-light-expanded")

        // 4. EN Dark — Expanded
        darkTheme = true
        saveScreenshot("en-dark-expanded")

        // 5. ZH Light — Expanded (preserves expanded state across locale switch!)
        darkTheme = false
        currentLocale = Locale.SIMPLIFIED_CHINESE
        composeRule.onNodeWithText("5 个子会话（3 空闲，2 已结束）").assertIsDisplayed()
        composeRule.onNodeWithText("等待上级").assertIsDisplayed()
        assertTrue(composeRule.onAllNodesWithText("已分离").fetchSemanticsNodes().isEmpty())
        saveScreenshot("zh-light-expanded")

        // 6. ZH Light — Collapse active fold and inspect collapsed idle/ended sections
        composeRule.onNodeWithTag(leadFoldTag).performClick()
        composeRule.onNodeWithText("3 个子会话").assertIsDisplayed()
        assertTrue(composeRule.onAllNodesWithText("Review iOS layout").fetchSemanticsNodes().isEmpty())
        saveScreenshot("zh-light-collapsed")

        // 7. ZH Dark — Expand idle historical tree fold
        darkTheme = true
        composeRule.onNodeWithTag("agents_list").performScrollToNode(hasText("Sprint review"))
        composeRule.onNodeWithTag(pastFoldTag).performClick()
        composeRule.onNodeWithTag("agents_list").performScrollToNode(hasText("Summarize fixes"))
        composeRule.onNodeWithText("Summarize fixes").assertIsDisplayed()
        saveScreenshot("zh-dark-idle-expanded")
    }

    @Test
    fun captureDeepCappedNestingAndAdoptedTerminalCorner() {
        val now = 1_760_000_000_000L
        val root = agent("antigravity", "d0", "Coordinator root", "idle", now - 1_000L, quiescence = "waitingChildren")
        val d1 = agent("codex", "d1", "Level 1 branch", "working", now - 2_000L, parent = "d0", supervisor = "d0", spawned = true)
        val d2 = agent("claude", "d2", "Level 2 branch", "working", now - 3_000L, parent = "d1", supervisor = "d1", spawned = true)
        val d3 = agent("cursor", "d3", "Level 3 capped parent", "working", now - 4_000L, parent = "d2", supervisor = "d2", spawned = true)
        val d4 = agent("grok", "d4", "Level 4 capped child", "working", now - 5_000L, parent = "d3", supervisor = "d3", spawned = true)
        val d3Sibling = agent("pi", "d3b", "Level 3 sibling after depth 4", "working", now - 6_000L, parent = "d2", supervisor = "d2", spawned = true)
        val adoptedLast = agent("dsh", "d1b", "Adopted terminal child", "working", now - 7_000L, parent = "external", supervisor = "d0", spawned = true)

        val mac = MacRuntimeState(
            macId = macId,
            name = "Design Studio",
            icon = "mac-studio",
            online = true,
            epoch = "visual-deep",
            caps = MockScenarios.caps,
            fullSynced = true,
        )
        val deepState = EngineState(
            connection = ConnectionState.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK),
            foreground = true,
            macs = mapOf(macId to mac),
            agents = mapOf(macId to listOf(root, d1, d2, d3, d4, d3Sibling, adoptedLast).associateBy { it.key }),
        )
        val controller = AppController.get(InstrumentationRegistry.getInstrumentation().targetContext)

        composeRule.setContent {
            val base = LocalContext.current
            val localizedContext = remember(base) {
                val config = Configuration(base.resources.configuration).apply { setLocale(Locale.US) }
                base.createConfigurationContext(config)
            }
            CompositionLocalProvider(
                LocalContext provides localizedContext,
                LocalConfiguration provides localizedContext.resources.configuration,
            ) {
                AskHumanTheme(darkTheme = false) {
                    AgentsScreen(
                        controller = controller,
                        state = deepState,
                        onSelectAgent = {},
                        onOpenRequest = {},
                        onEditSessionMark = { _, _, _ -> },
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
        }
        composeRule.onNodeWithText("Level 4 capped child").assertIsDisplayed()
        composeRule.onNodeWithText("Adopted terminal child").assertIsDisplayed()
        saveScreenshot("en-light-deep-nesting")
    }
}
