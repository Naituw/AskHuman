import XCTest
import AHProtocol
import AHMock
@testable import AHCore

/// The page of one todo against the mock Macs (docs/specs/todo-collaboration.md D5-D7): what it shows of a todo Agents work
/// on, and what the person's few writes do there.
@MainActor
final class TodoDetailStoreTests: XCTestCase {
    private let home = MockData.homeMacId

    private func make(
        _ todoId: String, scenario: MockBackend.Scenario = .todoCollab, macId: String? = nil
    ) -> (TodoDetailStore, MockBackend) {
        let backend = MockBackend(scenario: scenario, latency: 0)
        return (TodoDetailStore(backend: backend, macId: macId ?? home, todoId: todoId), backend)
    }

    func testATodoAnAgentAskedAboutShowsItsThreadOldestFirstAndWhoIsOnIt() async {
        let (store, _) = make(MockData.todoCollabWorking)
        XCTAssertEqual(store.phase, .loading)
        await store.load()
        XCTAssertEqual(store.phase, .loaded)
        XCTAssertTrue(store.found)
        XCTAssertEqual(store.detail?.state, "waiting")
        XCTAssertEqual(store.detail?.project?.name, "AskHuman")
        XCTAssertEqual(store.releasable, "Cursor")
        XCTAssertTrue(store.acceptsNotes)
        XCTAssertEqual(store.entries.map(\.id), ["entry-1", "entry-2", "entry-3", "entry-4"])
        XCTAssertEqual(store.entries[1].answer?.selected, ["Keep the plain list"])
        XCTAssertNil(store.entries[3].answer, "the question that still waits")
        XCTAssertEqual(store.leftOut, 0)
    }

    func testAFinishedTodoSaysWhoFinishedItAndTakesNoMoreWrites() async {
        let (store, _) = make(MockData.todoCollabDoneByAgent)
        await store.load()
        XCTAssertEqual(store.detail?.state, "done")
        XCTAssertEqual(store.detail?.doneBy, "Cursor")
        XCTAssertFalse(store.acceptsNotes)
        XCTAssertNil(store.releasable)
        XCTAssertFalse(store.remindable)
        XCTAssertEqual(store.entries.count, 2)
    }

    func testATodoTheMacNoLongerHasIsAnAnswerThatOffersNothing() async {
        let (store, backend) = make(MockData.todoCollabGone)
        await store.load()
        XCTAssertEqual(store.phase, .loaded)
        XCTAssertFalse(store.found)
        XCTAssertFalse(store.acceptsNotes)
        XCTAssertNil(store.releasable)
        let result = await store.addNote("anything")
        XCTAssertEqual(result, .failed, "there is no todo to write on")
        XCTAssertNil(store.notice, "nothing was sent")
        let sent = await backend.todoOps
        XCTAssertTrue(sent.isEmpty)
    }

    func testAMacThatDoesNotOpenTodoLinksSaysItNeedsAnUpdate() async {
        let (store, _) = make(MockData.todoCollabWorking, scenario: .demo)
        await store.load()
        XCTAssertEqual(store.phase, .failed(.needsUpdate))
    }

    func testAMacThatCannotBeReachedIsAFailureOnTheFirstReadAndANoticeOnLaterOnes() async {
        let (store, backend) = make(MockData.todoCollabWorking)
        await backend.setLink(.macOffline, for: home)
        await store.load()
        XCTAssertEqual(store.phase, .failed(.offline))

        await backend.setLink(.online, for: home)
        await store.load()
        XCTAssertEqual(store.phase, .loaded)

        await backend.setLink(.macOffline, for: home)
        await store.load()
        XCTAssertEqual(store.phase, .loaded, "what was shown stays")
        XCTAssertEqual(store.notice?.notice, .offline)
        XCTAssertTrue(store.found)
    }

    // MARK: notes

    func testANoteOfThePersonLandsOnTheThreadAsTheirs() async {
        let (store, backend) = make(MockData.todoCollabWorking)
        await store.load()
        let result = await store.addNote("  Use the existing row.  ")
        XCTAssertEqual(result, .sent)
        let sent = await backend.todoOps
        XCTAssertEqual(sent.map(\.op), ["note"])
        XCTAssertEqual(sent.first?.text, "Use the existing row.", "trimmed like every text of the person")
        XCTAssertEqual(sent.first?.todoId, MockData.todoCollabWorking)
        XCTAssertEqual(sent.first?.id, MockData.todoAskHumanProject, "the project the Mac named")
        XCTAssertEqual(store.entries.last?.text, "Use the existing row.")
        XCTAssertEqual(store.entries.last?.human, true)
        XCTAssertEqual(store.entries.count, 5)
        XCTAssertEqual(store.lastSentNoteID, store.entries.last?.id)
        XCTAssertNil(store.notice)
        XCTAssertFalse(store.writing)
    }

    func testABlankOrOverLongNoteIsRefusedBeforeItIsSent() async {
        let (store, backend) = make(MockData.todoCollabWorking)
        await store.load()
        let blank = await store.addNote("  \n ")
        XCTAssertEqual(blank, .refused(.empty))
        let long = await store.addNote(String(repeating: "x", count: Wire.todoTextMaxChars + 1))
        XCTAssertEqual(long, .refused(.tooLong))
        let sent = await backend.todoOps
        XCTAssertTrue(sent.isEmpty)
    }

    func testANoteWhoseAnswerWasLostIsSentAgainAndLandsOnce() async {
        let (store, backend) = make(MockData.todoCollabNoted)
        await store.load()
        await backend.setLoseNextTodoAnswers(1)
        let result = await store.addNote("Second thought.")
        XCTAssertEqual(result, .sent)
        let sent = await backend.todoOps
        XCTAssertEqual(sent.map(\.clientMsgId).count, 2)
        XCTAssertEqual(Set(sent.map(\.clientMsgId)).count, 1, "the same write both times")
        XCTAssertEqual(store.entries.map(\.text).filter { $0 == "Second thought." }.count, 1)
        XCTAssertNil(store.notice)
    }

    func testANoteOnATodoThatWentAwayIsAnAnswerThatSaysSo() async {
        let (store, backend) = make(MockData.todoCollabWorking)
        await store.load()
        await backend.simulateTodoGone(macId: home, projectId: MockData.todoAskHumanProject, todoId: MockData.todoCollabWorking)
        let result = await store.addNote("Too late.")
        XCTAssertEqual(result, .failed, "the text stays with the person")
        XCTAssertEqual(store.notice?.notice, .changedElsewhere)
        XCTAssertFalse(store.found, "the page shows what the Mac has now")
    }

    // MARK: claim and reminder

    func testThePersonTakesTheClaimAwayFromTheAgentAndTheTodoIsPlainAgain() async {
        let (store, backend) = make(MockData.todoCollabClaimed)
        await store.load()
        XCTAssertEqual(store.detail?.state, "claimed")
        XCTAssertEqual(store.releasable, "Claude Code")
        await store.release()
        XCTAssertEqual(store.detail?.state, "pending")
        XCTAssertNil(store.releasable)
        XCTAssertNil(store.detail?.claimedBy)
        let sent = await backend.todoOps
        XCTAssertEqual(sent.map(\.op), ["release"])
    }

    func testTurningTheReminderOnDropsTheAgentsClaimAndTurningItOffLeavesTheTodoOpen() async {
        let (store, backend) = make(MockData.todoCollabClaimed)
        await store.load()
        await store.setReminder(true)
        XCTAssertEqual(store.detail?.reminderOnly, true)
        XCTAssertNil(store.detail?.claimedBy, "a reminder is nobody's to work on")
        await store.setReminder(false)
        XCTAssertEqual(store.detail?.reminderOnly, false)
        XCTAssertEqual(store.detail?.state, "pending")
        let sent = await backend.todoOps
        XCTAssertEqual(sent.map(\.op), ["remind", "remind"])
        XCTAssertEqual(sent.map(\.on), [true, false])
    }

    // MARK: staying current

    func testAnAgentsQuestionShowsOnceThePageIsReadAgain() async {
        let (store, backend) = make(MockData.todoCollabNoted)
        await store.load()
        XCTAssertEqual(store.detail?.state, "pending")
        await backend.simulateThreadEntry(
            macId: home, todoId: MockData.todoCollabNoted,
            TodoThreadEntry(
                id: "entry-new", atMs: 9, by: "Cursor", kind: "question", text: "Which colour?",
                options: [TodoThreadOption(text: "Grey")]
            )
        )
        XCTAssertEqual(store.detail?.state, "pending", "the page does not move by itself")
        await store.load()
        XCTAssertEqual(store.detail?.state, "waiting")
        XCTAssertEqual(store.entries.last?.text, "Which colour?")
    }

    func testAChangeDuringASlowReadLoadsTheNewThreadAfterIt() async {
        let (store, backend) = make(MockData.todoCollabNoted)
        await backend.holdNextTodoDetailRead()
        let slow = Task { await store.load() }
        for _ in 0..<300 where await !backend.isHoldingTodoDetailRead { try? await Task.sleep(for: .milliseconds(10)) }
        let held = await backend.isHoldingTodoDetailRead
        XCTAssertTrue(held, "the first read is on its way")

        await backend.simulateThreadEntry(
            macId: home, todoId: MockData.todoCollabNoted,
            TodoThreadEntry(id: "entry-new", atMs: 9, by: "Cursor", kind: "question", text: "Which colour?")
        )
        let refresh = store.enqueueLoad()
        await backend.releaseTodoDetailRead()
        await slow.value
        await refresh.value
        XCTAssertEqual(store.detail?.state, "waiting")
        XCTAssertEqual(store.entries.last?.text, "Which colour?")
    }
}
