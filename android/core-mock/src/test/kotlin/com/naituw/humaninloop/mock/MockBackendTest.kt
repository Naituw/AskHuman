package com.naituw.humaninloop.mock

import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.mock.MockScenarios.BUILD
import com.naituw.humaninloop.mock.MockScenarios.LAPTOP
import com.naituw.humaninloop.mock.MockScenarios.PREVIEW
import com.naituw.humaninloop.mock.MockScenarios.PROJECT
import com.naituw.humaninloop.mock.MockScenarios.REVIEW
import com.naituw.humaninloop.mock.MockScenarios.STUDIO
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test

class MockBackendTest {
    @Test
    fun previewAnswerAttachmentsNotesConfirmationAndHistory() = runTest {
        val mock = MockBackend()
        val api: RemoteBackend = mock
        api.start()
        val state = api.state
        assertEquals(2, state.value.macs.size)
        val reviewView = state.value.request(STUDIO, "review")!!.view!!
        val ask = reviewView.ask!!
        assertEquals(2, ask.questions.size)
        assertTrue(ask.message.text.contains("mermaid") && ask.message.text.contains("html preview"))
        assertTrue(ask.message.text.contains("askhuman://agent/$BUILD"))
        assertTrue(ask.message.text.contains("askhuman://todo/t1"))
        assertTrue(state.value.macs.getValue(STUDIO).caps.agentRefs)
        assertTrue(reviewView.refs.any { it.kind == "agent" && it.resolvedId == BUILD })
        assertTrue(reviewView.refs.any { it.kind == "agent" && it.resolvedId == MockScenarios.BENCH && it.state == "idle" })
        assertTrue(reviewView.refs.any { it.kind == "agent" && it.resolvedId == MockScenarios.SHIP && it.state == "ended" })
        assertTrue(reviewView.refs.any { it.kind == "agent" && it.id == "cursor:dup9" && it.ambiguous })
        assertTrue(reviewView.refs.any { it.kind == "todo" && it.id == "t1" && it.state == "claimed" })
        api.openRequest(STUDIO, "review")
        assertFalse(state.value.request(STUDIO, "review")!!.unread)
        val trace = api.fetchInlineAssetLink(STUDIO, "review", MockScenarios.traceKey)!!
        assertEquals(trace.sha256, sha256Hex(api.fetchAsset(STUDIO, trace.assetId)))
        val file = api.stageUpload(STUDIO, "answer.txt", "text/plain", "Approved".encodeToByteArray())
        assertTrue(state.value.uploads.getValue(file).complete)
        api.saveDraft(STUDIO, "review", Draft(listOf(DraftAnswer(text = "Canary"))))
        assertTrue(state.value.request(STUDIO, "review")!!.hasDraft)
        api.fetchSessionHistory(STUDIO, REVIEW)
        val historyExchange = state.value.sessionHistory.values.single().single().items.single()
        assertEquals("baseline", historyExchange.id)
        assertTrue(historyExchange.refs.any { it.kind == "agent" && it.resolvedId == BUILD })
        val exchange = api.fetchHistoryExchange(STUDIO, "baseline")!!
        assertEquals(listOf("hist:baseline:0", "hist:baseline:1"), exchange.pictures.map { it.assetId })
        assertEquals(exchange, state.value.historyExchanges[RequestKey(STUDIO, "baseline")])
        assertNull(api.fetchAttachmentLink(STUDIO, "report", MockScenarios.launchKey, image = false))
        assertEquals("shot-launch", api.fetchAttachmentLink(STUDIO, "report", MockScenarios.launchKey, image = true)?.assetId)
        assertEquals("trace", api.fetchAttachmentLink(STUDIO, "report", MockScenarios.traceKey, image = false)?.assetId)
        assertNull(api.fetchAttachmentLink(STUDIO, "report", MockScenarios.traceKey, image = true))
        api.submitAnswer(STUDIO, "review", listOf(AnswerItem(0, listOf(0), files = listOf(file)), AnswerItem(1, listOf(1))))
        assertTrue(state.value.sessionHistory.isEmpty())
        assertNull(api.loadDraft(STUDIO, "review"))
        assertEquals(2, state.value.history.first().answers.size)
        api.submitConfirm(LAPTOP, "permission", 0)
        assertEquals("Allow once", state.value.history.first().confirmChoice)
        val notes = state.value.inbox.filter { it.view?.ask?.isNote == true }
        assertEquals(2, notes.size)
        api.ackNotesBatch(STUDIO, notes.map { it.requestId })
        assertEquals(0, state.value.macs.getValue(STUDIO).pendingCount)
        api.cancelRequest(LAPTOP, "layout")
        assertTrue(state.value.inbox.isEmpty())
        assertEquals(HistoryOutcome.CANCELLED, state.value.history.first().outcome)
        api.deleteLocalHistory(state.value.history.first().id)
        api.clearLocalHistory()
        assertTrue(state.value.history.isEmpty() && state.value.titleTimelines.isEmpty())
        api.shutdown()
    }

    @Test
    fun watchesInterjectionsMarksTasksAndAway() = runTest {
        val mock = MockBackend()
        val state = mock.state
        mock.openWatch(STUDIO, BUILD)
        mock.openWatch(LAPTOP, PREVIEW)
        assertTrue(runCatching { mock.openWatch(STUDIO, REVIEW) }.isFailure)
        mock.setForeground(false)
        assertTrue(state.value.watches.values.none { it.active })
        mock.setForeground(true)
        assertEquals(2, state.value.watches.values.count { it.active })
        mock.closeWatch(LAPTOP, PREVIEW)
        mock.setFollow(STUDIO, REVIEW, true)
        mock.sendInterject(STUDIO, BUILD, "Check coverage")
        mock.queryInterject(STUDIO, BUILD, editable = true)
        assertEquals("Check coverage", state.value.interjects.getValue(AgentKey(STUDIO, BUILD)).text)
        val clearId = mock.clearInterject(STUDIO, BUILD)
        assertEquals(InterjectState(BUILD, 0u, clientMsgId = clearId), state.value.interjects[AgentKey(STUDIO, BUILD)])
        mock.editSessionMark(STUDIO, REVIEW, MarkView("r", "blue", " Test   run "))
        assertEquals("R", state.value.macs.getValue(STUDIO).marks.getValue(REVIEW).glyph)
        mock.editSessionTitle(STUDIO, REVIEW, "Refine launch")
        assertEquals("Benchmark launch", state.value.titleTimelines.first().changes.first().title)
        assertEquals("Refine launch", state.value.agents.getValue(STUDIO).getValue(REVIEW).title)
        mock.loadTaskSkills(STUDIO, PROJECT, "codex")
        mock.loadTaskTodos(STUDIO, PROJECT)
        assertTrue(state.value.taskSkills.getValue(STUDIO).skills.isNotEmpty())
        val id = mock.createTask(STUDIO, TaskCreate("job", PROJECT, "codex", "ask", "Check links"))
        assertEquals("launched", state.value.tasks.getValue(id).stage)
        mock.setMode(listOf(STUDIO, LAPTOP), ComputerMode.AWAY, "Finish the tests")
        mock.setSessionAway(STUDIO, REVIEW, "mute")
        assertTrue(state.value.macs.values.all { it.away?.global?.note == "Finish the tests" })
        assertEquals("review", state.value.macs.getValue(STUDIO).away?.sessions?.single()?.sessionId)
        mock.setMode(listOf(STUDIO), ComputerMode.NORMAL)
        assertNull(state.value.macs.getValue(STUDIO).away?.global)
    }

    @Test
    fun singleModeTargetRemainsPickedUntilItReconnects() {
        val macs = MockBackend().state.value.macs
        val offline = macs.getValue(STUDIO).copy(online = false)
        assertFalse(offline.canSet(ComputerMode.AWAY))
        assertEquals(setOf(STUDIO), listOf(offline).initialModeSelection(ComputerMode.AWAY))
        assertEquals(setOf(STUDIO), listOf(offline).initialModeSelection(ComputerMode.PAUSED))
        val both = listOf(offline, macs.getValue(LAPTOP))
        assertTrue(both.initialModeSelection(ComputerMode.PAUSED).isEmpty())
        assertEquals(setOf(LAPTOP), both.initialModeSelection(ComputerMode.AWAY))
    }

    @Test
    fun pauseAndResumeArePerComputerAndPreserveSessionOptOut() = runTest {
        val mock = MockBackend()
        fun studio() = mock.state.value.macs.getValue(STUDIO)
        assertFalse(studio().copy(away = AwayState(1u)).canSet(ComputerMode.PAUSED))
        assertFalse(studio().copy(online = false).canSet(ComputerMode.PAUSED))
        mock.setSessionAway(STUDIO, REVIEW, "mute")
        mock.setMode(listOf(STUDIO), ComputerMode.PAUSED)
        assertEquals(ComputerMode.PAUSED, studio().mode)
        assertNotNull(studio().away?.pausedSinceMs)
        mock.setMode(listOf(LAPTOP), ComputerMode.AWAY)
        mock.setMode(listOf(LAPTOP), ComputerMode.NORMAL)
        assertEquals(ComputerMode.PAUSED, studio().mode)
        mock.setMode(listOf(STUDIO), ComputerMode.NORMAL)
        assertEquals(ComputerMode.NORMAL, studio().mode)
        assertEquals("mute", studio().away?.sessions?.single()?.mode)
        mock.setSessionAway(STUDIO, REVIEW, "follow")
        assertTrue(studio().away!!.sessions.isEmpty())
    }

    @Test
    fun todoWritesStayVisibleAcrossProxySwitches() = runTest {
        val mock = MockBackend()
        fun todos() = mock.state.value.selectedTodos
        mock.selectTodoSource(TodoSource.ICloud)
        mock.releaseTodoClaim(PROJECT, "t1")
        assertNull(todos().lists.getValue(PROJECT).pending.first().claimedBy)
        mock.addTodo(PROJECT, "Check a11y")
        val id = todos().lastAck!!.todoId!!
        mock.updateTodo(PROJECT, id, "Check contrast")
        val reminder = mock.setTodoReminderOnly(PROJECT, id, true)
        assertEquals(reminder, todos().lastAck?.clientMsgId)
        assertTrue(todos().lists.getValue(PROJECT).pending.single { it.id == id }.reminderOnly)
        mock.addTodoNote(PROJECT, id, "Include dark mode")
        mock.reorderTodos(PROJECT, listOf(id, "t2", "t1"))
        assertEquals("Check contrast", todos().lists.getValue(PROJECT).pending.first().text)
        mock.setMacOnline(STUDIO, false)
        assertEquals(LAPTOP, todos().proxyMacId)
        mock.loadTodoDetail(id)
        assertEquals("Include dark mode", todos().details.getValue(id).thread.single().text)
        assertTrue(todos().details.getValue(id).reminderOnly)
        mock.setTodoReminderOnly(PROJECT, id, false)
        assertFalse(todos().details.getValue(id).reminderOnly)
        mock.completeTodo(PROJECT, id)
        assertEquals(id, todos().lists.getValue(PROJECT).history.first().id)
        mock.restoreTodo(PROJECT, id)
        mock.deleteTodo(PROJECT, id)
        assertEquals(2uL, todos().lists.getValue(PROJECT).pendingTotal)
    }

    @Test
    fun offlineRemovalRestoresDraftAndReconnectDrainsOutbox() = runTest {
        val mock = MockBackend(MockScenarios.offline())
        val draft = Draft(listOf(DraftAnswer(text = "Hold")))
        mock.saveDraft(STUDIO, "review", draft)
        mock.dismissOfflineRequest(STUDIO, "review")
        assertTrue(mock.state.value.request(STUDIO, "review")!!.locallyDismissedWhileOffline)
        mock.submitConfirm(LAPTOP, "permission", 1)
        assertEquals(1, mock.state.value.outbox.size)
        mock.reconnect()
        assertFalse(mock.state.value.request(STUDIO, "review")!!.locallyDismissedWhileOffline)
        assertEquals(draft, mock.loadDraft(STUDIO, "review"))
        assertTrue(mock.state.value.outbox.isEmpty())
        mock.simulateError()
        assertTrue(mock.state.value.connection is ConnectionState.Error)
        mock.reconnect()
        mock.startPairing("demo")
        mock.acceptPairing()
        assertEquals(3, mock.state.value.macs.size)
        val cleanup = mutableListOf<EngineEvent.MacUnpaired>()
        backgroundScope.launch(start = CoroutineStart.UNDISPATCHED) {
            mock.events.filterIsInstance<EngineEvent.MacUnpaired>().collect { cleanup.add(it) }
        }
        mock.unpairMac(STUDIO)
        assertFalse(mock.state.value.inbox.any { it.macId == STUDIO })
        mock.forgetAll()
        assertTrue(mock.state.value.macs.isEmpty())
        testScheduler.runCurrent()
        assertEquals(listOf(EngineEvent.MacUnpaired(STUDIO), EngineEvent.MacUnpaired(null)), cleanup)
    }
}
