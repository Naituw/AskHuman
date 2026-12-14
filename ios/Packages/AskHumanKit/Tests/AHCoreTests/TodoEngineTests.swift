import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// The engine's side of the todo screen: requests and their answers, the verdict of a write, timeouts,
/// a Mac that goes away, and the change subscription.
final class TodoEngineTests: XCTestCase {
    private let todoCaps = Caps(newTask: true, interject: true, watch: true, todos: true, answerTodos: true)

    private func pairedHarness(todos: Bool = true) async -> Harness {
        let h = Harness()
        h.mac.caps = todos ? todoCaps : Caps(newTask: true, interject: true, watch: true)
        h.mac.todoProjectsReply = TodoProjects(
            rev: 7, mode: "icloud", sync: TodoSyncInfo(),
            projects: [TodoProjectRow(id: "p1", name: "AskHuman", pending: 1, scope: "synced", section: "synced")]
        )
        h.mac.todoLists["p1"] = ProjectTodos(id: "p1", rev: 7, name: "AskHuman", pending: [TodoItem(id: "t1", text: "One")])
        await h.pair()
        return h
    }

    // MARK: reads

    @MainActor
    func testAnswersShareTheProjectReadButKeepTheirOwnPicks() async throws {
        let h = await pairedHarness()
        let state = await h.state()
        let mac = try XCTUnwrap(state.macs.first)
        let ask = AskView(
            isMarkdown: false, message: MessageView(text: "Review", files: []),
            questions: [QuestionView(text: "Next?", options: [])], selectOnly: false, single: false
        )
        func picker(_ id: String) -> RequestTodoPicker {
            let composer = AnswerComposer(key: id, ask: ask, drafts: MemoryDraftStore())
            return RequestTodoPicker(backend: h.engine, composer: composer, macId: mac.id, projectKey: "project", mac: mac)
        }
        let first = picker("first")
        let second = picker("second")
        let project = first.projectId
        let list = ProjectTodos(id: project, rev: 8, name: "Project", pending: [TodoItem(id: "t1", text: "One")])
        let suite = "todo-read-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let tab = TodosStore(backend: h.engine, defaults: defaults)
        tab.update(macs: state.macs, foreground: true)
        tab.setVisible(true)
        defer { tab.setVisible(false) }
        await eventually("project index ready") { tab.projectsState == .loaded }
        h.mac.ignoreTodoReads = true
        tab.open(TodoListedProject(macId: mac.id, row: TodoProjectRow(id: project, name: "Project", pending: 1)))
        await eventually("project list requested") { h.mac.count(TodoListGet.type) == 1 }
        let a = Task { await first.load() }
        let b = Task { await second.load() }
        let key = PhoneEngine.todoListKey(mac.id, project)
        await eventually("both answer forms to join the project read") { await h.engine.todoListReaders[key]?.count == 3 }
        XCTAssertEqual(first.cardState, .loading)
        XCTAssertEqual(second.cardState, .loading)
        await h.mac.sendDown(list, to: h.phoneId)
        await eventually("project tab loaded") { tab.listState == .loaded }
        XCTAssertEqual(tab.list?.rev, 8)
        await a.value
        await b.value
        XCTAssertEqual(h.mac.count(TodoListGet.type), 1)
        XCTAssertEqual(first.cardState, .loaded)
        XCTAssertEqual(second.cardState, .loaded)
        XCTAssertEqual(second.todos.map(\.id), ["t1"])
        first.toggle("t1")
        XCTAssertEqual(first.pickedCount, 1)
        XCTAssertEqual(second.pickedCount, 0)
    }

    func testCancellingTheFirstReaderKeepsTheSecondAndLaterReadsAreFresh() async throws {
        let h = await pairedHarness()
        let mac = h.mac.macId
        let key = PhoneEngine.todoListKey(mac, "p1")
        h.mac.ignoreTodoReads = true
        let first = Task { try await h.engine.todoList(macId: mac, projectId: "p1") }
        await eventually("a list request") { h.mac.count(TodoListGet.type) == 1 }
        let second = Task { try await h.engine.todoList(macId: mac, projectId: "p1") }
        await eventually("two readers") { await h.engine.todoListReaders[key]?.count == 2 }
        first.cancel()
        do {
            _ = try await first.value
            XCTFail("cancelled")
        } catch BackendError.cancelled {}
        await h.mac.sendDown(ProjectTodos(id: "p1", rev: 6, name: "Earlier"), to: h.phoneId)
        let shared = try await second.value
        XCTAssertEqual(shared.rev, 6)
        h.mac.ignoreTodoReads = false
        let fresh = try await h.engine.todoList(macId: mac, projectId: "p1")
        XCTAssertEqual(fresh.rev, 7)
        XCTAssertEqual(h.mac.count(TodoListGet.type), 2)
    }

    func testOnlyTheSameProjectOnTheSameMacSharesARead() async throws {
        let h = await pairedHarness()
        let other = TestMac(broker: h.broker, user: "u1", clock: h.clock, macName: "Other Mac")
        defer { other.stop() }
        other.caps = todoCaps
        other.todoLists["p1"] = ProjectTodos(id: "p1", name: "Other Mac")
        await other.start(password: "pw")
        await h.engine.startPairing(code: other.startPairing(password: "pw"))
        await eventually("second pairing") { other.sas != nil }
        await other.allow()
        await eventually("both Macs online") { await h.state().macs.filter { $0.link == .online }.count == 2 }

        h.mac.ignoreTodoReads = true
        let first = Task { try await h.engine.todoList(macId: h.mac.macId, projectId: "p1") }
        await eventually("first Mac waiting") { h.mac.count(TodoListGet.type) == 1 }
        let another = Task { try await h.engine.todoList(macId: h.mac.macId, projectId: "different") }
        let remote = Task { try await h.engine.todoList(macId: other.macId, projectId: "p1") }
        await eventually("independent reads") { h.mac.count(TodoListGet.type) == 2 && other.count(TodoListGet.type) == 1 }
        await h.mac.sendDown(ProjectTodos(id: "different", found: false, name: ""), to: h.phoneId)
        await h.mac.sendDown(ProjectTodos(id: "p1", name: "Home Mac"), to: h.phoneId)
        let results = try await (first.value, another.value, remote.value)
        XCTAssertEqual(results.0.name, "Home Mac")
        XCTAssertFalse(results.1.found)
        XCTAssertEqual(results.2.name, "Other Mac")
    }

    private func pendingListReaders(_ h: Harness) async -> [Task<ProjectTodos, Error>] {
        let key = PhoneEngine.todoListKey(h.mac.macId, "p1")
        h.mac.ignoreTodoReads = true
        let readers = (0..<2).map { _ in Task { try await h.engine.todoList(macId: h.mac.macId, projectId: "p1") } }
        await eventually("shared list") {
            await h.engine.todoListReaders[key]?.count == 2 && h.mac.count(TodoListGet.type) == 1
        }
        return readers
    }

    func testAListTimeoutReachesEveryReaderAndAllowsRetry() async throws {
        let h = await pairedHarness()
        let readers = await pendingListReaders(h)
        await h.pass(seconds: Int(PhoneEngine.todoReadTimeout) + 2)
        for reader in readers {
            do {
                _ = try await reader.value
                XCTFail("timeout")
            } catch BackendError.timedOut {}
        }
        h.mac.ignoreTodoReads = false
        let retry = try await h.engine.todoList(macId: h.mac.macId, projectId: "p1")
        XCTAssertEqual(retry.rev, 7)
        XCTAssertEqual(h.mac.count(TodoListGet.type), 2)
    }

    func testTheProjectsAndTheListOfAProjectComeBackFromTheMac() async throws {
        let h = await pairedHarness()
        let projects = try await h.engine.todoProjects(macId: h.mac.macId)
        XCTAssertEqual(projects.mode, "icloud")
        XCTAssertEqual(projects.projects.map(\.id), ["p1"])

        let list = try await h.engine.todoList(macId: h.mac.macId, projectId: "p1")
        XCTAssertEqual(list.pending.map(\.text), ["One"])
        let missing = try await h.engine.todoList(macId: h.mac.macId, projectId: "gone")
        XCTAssertFalse(missing.found, "a project the Mac does not know is an answer, not an error")
    }

    func testAMacFromBeforeTheTodoScreenIsNotAsked() async throws {
        let h = await pairedHarness(todos: false)
        do {
            _ = try await h.engine.todoProjects(macId: h.mac.macId)
            XCTFail("unsupported")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "unsupported")
        }
        XCTAssertEqual(h.mac.count(TodoProjectsGet.type), 0, "nothing goes out to a Mac that cannot answer")
    }

    func testAnUnknownMacIsRefused() async throws {
        let h = await pairedHarness()
        do {
            _ = try await h.engine.todoProjects(macId: "nobody")
            XCTFail("unknown")
        } catch BackendError.macOffline {}
    }

    func testNoAnswerIsATimeout() async throws {
        let h = await pairedHarness()
        h.mac.ignoreTodoReads = true
        let task = Task { try await h.engine.todoProjects(macId: h.mac.macId) }
        await eventually("the Mac to get the request") { h.mac.count(TodoProjectsGet.type) == 1 }
        await h.pass(seconds: Int(PhoneEngine.todoReadTimeout) + 2)
        do {
            _ = try await task.value
            XCTFail("timeout")
        } catch BackendError.timedOut {}
    }

    func testAMacThatGoesAwayFailsEveryListReaderAtOnce() async throws {
        let h = await pairedHarness()
        let readers = await pendingListReaders(h)
        await h.mac.publishPresence(online: false)
        for reader in readers {
            do {
                _ = try await reader.value
                XCTFail("offline")
            } catch BackendError.macOffline {}
        }
        do {
            _ = try await h.engine.todoProjects(macId: h.mac.macId)
            XCTFail("offline")
        } catch BackendError.macOffline {}
    }

    func testProjectIndexReadsStillRejectDuplicates() async throws {
        let h = await pairedHarness()
        h.mac.ignoreTodoReads = true
        let first = Task { try await h.engine.todoProjects(macId: h.mac.macId) }
        await eventually("the first request to be out") { h.mac.count(TodoProjectsGet.type) == 1 }
        do {
            _ = try await h.engine.todoProjects(macId: h.mac.macId)
            XCTFail("busy")
        } catch BackendError.unavailable(let reason) {
            XCTAssertEqual(reason, "busy")
        }
        first.cancel()
        _ = try? await first.value
    }

    // MARK: one todo by its id

    private func linkingHarness(collectEvents: Bool = true) async -> Harness {
        let h = Harness(collectEvents: collectEvents)
        h.mac.caps = Caps(newTask: true, interject: true, watch: true, todos: true, messageRefs: true)
        h.mac.todoDetails["t1"] = TodoDetail(
            todoId: "t1", state: "waiting", project: TodoDetailProject(id: "p1", name: "AskHuman"), text: "One",
            claimedBy: "Cursor", thread: [TodoThreadEntry(id: "e1", atMs: 5, by: "Cursor", kind: "note", text: "Started")]
        )
        await h.pair()
        return h
    }

    func testATodoIsReadByItsIdAloneWithItsThread() async throws {
        let h = await linkingHarness()
        let detail = try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1")
        XCTAssertTrue(detail.found)
        XCTAssertEqual(detail.state, "waiting")
        XCTAssertEqual(detail.project, TodoDetailProject(id: "p1", name: "AskHuman"))
        XCTAssertEqual(detail.claimedBy, "Cursor")
        XCTAssertEqual(detail.thread.map(\.text), ["Started"])
    }

    @MainActor
    func testMacChangesReloadOnlyTheOpenDetailOnThatMac() async {
        let h = await linkingHarness(collectEvents: false)
        let app = AppStore(backend: h.engine, drafts: h.store, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        await app.start()
        let macId = h.mac.macId
        let page = TodoDetailStore(backend: h.engine, macId: macId, todoId: "t1")
        let other = TodoDetailStore(backend: h.engine, macId: "another", todoId: "t1")
        let closed = TodoDetailStore(backend: h.engine, macId: macId, todoId: "t2")
        await page.load()
        XCTAssertEqual(page.entries.map(\.text), ["Started"])
        XCTAssertEqual(h.mac.todoWatches, [])

        // The existing watch sends its current revision first.
        h.mac.todoDetails["t1"]?.rev = 7
        app.setTodoDetail(page, visible: true)
        await eventually { page.detail?.rev == 7 }
        app.setTodoDetail(other, visible: true)
        app.setTodoDetail(closed, visible: true)
        app.setTodoDetail(closed, visible: false)
        h.mac.lock.withLock {
            h.mac.todoDetails["t1"] = TodoDetail(
                todoId: "t1", rev: 8, state: "claimed", text: "Updated",
                thread: [TodoThreadEntry(id: "e2", atMs: 6, by: "Cursor", kind: "note", text: "Ready")]
            )
        }
        await h.mac.sendTodoChanged(rev: 8)
        await h.mac.sendTodoChanged(rev: 9)
        await eventually { page.entries.last?.text == "Ready" && h.mac.count(TodoGet.type) == 4 }
        XCTAssertEqual(page.detail?.text, "Updated")
        XCTAssertEqual(page.detail?.state, "claimed")
        XCTAssertEqual(page.phase, .loaded)
        XCTAssertNil(page.lastSentNoteID)
        XCTAssertNil(page.notice)
        XCTAssertEqual(other.phase, .loading)
        XCTAssertNil(closed.detail)
        XCTAssertEqual(h.mac.count(TodoListGet.type), 0)
        XCTAssertEqual(h.mac.todoWatches, [true])
        app.setTodoDetail(page, visible: false)
        await eventually { h.mac.todoWatches == [true, false] }
    }

    func testATodoTheMacDoesNotHaveIsAnAnswerNotAnError() async throws {
        let h = await linkingHarness()
        let detail = try await h.engine.todoDetail(macId: h.mac.macId, todoId: "nobody")
        XCTAssertFalse(detail.found)
        XCTAssertEqual(detail.state, "gone")
    }

    func testAMacThatDoesNotOpenTodoLinksIsNotAsked() async throws {
        let h = await pairedHarness()
        do {
            _ = try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1")
            XCTFail("unsupported")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "unsupported")
        }
        XCTAssertEqual(h.mac.count(TodoGet.type), 0, "nothing goes out to a Mac that cannot answer")
    }

    func testNoAnswerToAReadOfATodoIsATimeoutAndAMacThatGoesAwayFailsItAtOnce() async throws {
        let h = await linkingHarness()
        h.mac.ignoreTodoReads = true
        let slow = Task { try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1") }
        await eventually("the Mac to get the request") { h.mac.count(TodoGet.type) == 1 }
        await h.pass(seconds: Int(PhoneEngine.todoReadTimeout) + 2)
        do {
            _ = try await slow.value
            XCTFail("timeout")
        } catch BackendError.timedOut {}

        let lost = Task { try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1") }
        await eventually("the second request") { h.mac.count(TodoGet.type) == 2 }
        await h.mac.publishPresence(online: false)
        do {
            _ = try await lost.value
            XCTFail("offline")
        } catch BackendError.macOffline {}
    }

    func testTwoTodosAreReadAtOnceButNotTheSameOneTwice() async throws {
        let h = await linkingHarness()
        h.mac.todoDetails["t2"] = TodoDetail(todoId: "t2", state: "pending", text: "Two")
        h.mac.ignoreTodoReads = true
        let first = Task { try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1") }
        await eventually("the first request to be out") { h.mac.count(TodoGet.type) == 1 }
        do {
            _ = try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t1")
            XCTFail("busy")
        } catch BackendError.unavailable(let reason) {
            XCTAssertEqual(reason, "busy")
        }
        h.mac.ignoreTodoReads = false
        let other = try await h.engine.todoDetail(macId: h.mac.macId, todoId: "t2")
        XCTAssertEqual(other.text, "Two")
        first.cancel()
        _ = try? await first.value
    }

    // MARK: writes

    func testAWriteComesBackWithTheMacsListAndTheIdItMade() async throws {
        let h = await pairedHarness()
        let op = TodoOperation(clientMsgId: "m1", id: "p1", op: "add", text: "Two")
        let ack = try await h.engine.todoApply(macId: h.mac.macId, operation: op)
        XCTAssertEqual(ack.status, "ok")
        XCTAssertEqual(ack.todoId, "t-new")
        XCTAssertEqual(ack.list?.pending.map(\.text), ["Two"])
        XCTAssertEqual(h.mac.todoOps.map(\.clientMsgId), ["m1"])
    }

    func testARefusalIsAnAnswerNotAnError() async throws {
        let h = await pairedHarness()
        h.mac.todoAnswer = { op in
            TodoAck(
                clientMsgId: op.clientMsgId, status: "rejected", reason: "tooLong",
                list: ProjectTodos(id: op.id, rev: 9, name: "AskHuman", pending: [TodoItem(id: "t1", text: "One")])
            )
        }
        let ack = try await h.engine.todoApply(macId: h.mac.macId, operation: TodoOperation(clientMsgId: "m1", id: "p1", op: "add", text: "x"))
        XCTAssertEqual(ack.status, "rejected")
        XCTAssertEqual(ack.reason, "tooLong")
        XCTAssertEqual(ack.list?.rev, 9)
    }

    func testAWriteNobodyAnswersTimesOutAndMayBeSentAgainWithTheSameId() async throws {
        let h = await pairedHarness()
        h.mac.todoAnswer = { _ in nil }
        let op = TodoOperation(clientMsgId: "m1", id: "p1", op: "complete", todoId: "t1")
        let task = Task { try await h.engine.todoApply(macId: h.mac.macId, operation: op) }
        await eventually("the Mac to get the write") { h.mac.todoOps.count == 1 }
        await h.pass(seconds: Int(PhoneEngine.todoWriteTimeout) + 2)
        do {
            _ = try await task.value
            XCTFail("timeout")
        } catch BackendError.timedOut {}

        // The same write again (the Mac would replay its first answer); this time the Mac answers.
        h.mac.todoAnswer = nil
        let ack = try await h.engine.todoApply(macId: h.mac.macId, operation: op)
        XCTAssertEqual(ack.status, "ok")
        XCTAssertEqual(h.mac.todoOps.map(\.clientMsgId), ["m1", "m1"])
    }

    // MARK: change subscription

    func testTheNudgeIsHeardOnlyWhileTheScreenWantsIt() async throws {
        let h = await pairedHarness()
        await h.mac.sendTodoChanged(rev: 3)
        try await Task.sleep(nanoseconds: 60_000_000)
        XCTAssertFalse(h.events.contains(.todoChanged(macId: h.mac.macId, rev: 3)), "nobody asked")

        await h.engine.todoWatch(macId: h.mac.macId, on: true)
        await eventually("the subscription to reach the Mac") { h.mac.todoWatches == [true] }
        await eventually("the Mac's answer to being watched") { h.events.contains(.todoChanged(macId: h.mac.macId, rev: 7)) }
        await h.mac.sendTodoChanged(rev: 8)
        await eventually("the nudge") { h.events.contains(.todoChanged(macId: h.mac.macId, rev: 8)) }

        await h.engine.todoWatch(macId: h.mac.macId, on: false)
        await eventually("the unsubscription") { h.mac.todoWatches == [true, false] }
        await h.mac.sendTodoChanged(rev: 9)
        try await Task.sleep(nanoseconds: 60_000_000)
        XCTAssertFalse(h.events.contains(.todoChanged(macId: h.mac.macId, rev: 9)))
    }

    func testTheSubscriptionIsRepeatedAfterTheMacCameBack() async throws {
        let h = await pairedHarness()
        await h.engine.todoWatch(macId: h.mac.macId, on: true)
        await eventually("the subscription") { h.mac.todoWatches == [true] }

        await h.mac.publishPresence(online: false)
        await eventually("offline") { await h.state().macs.first?.link == .macOffline }
        await h.mac.publishPresence(online: true)
        await eventually("subscribed again after the handshake") { h.mac.todoWatches == [true, true] }
    }

    func testNothingIsSubscribedOnAMacThatCannotServeTodos() async throws {
        let h = await pairedHarness(todos: false)
        await h.engine.todoWatch(macId: h.mac.macId, on: true)
        try await Task.sleep(nanoseconds: 60_000_000)
        XCTAssertTrue(h.mac.todoWatches.isEmpty)
    }
}
