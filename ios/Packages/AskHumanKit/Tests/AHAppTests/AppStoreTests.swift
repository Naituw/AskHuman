import XCTest
import AHProtocol
import AHStore
@testable import AHMock
@testable import AHCore

@MainActor
final class AppStoreTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!
    private var defaults: UserDefaults!

    private func make(
        _ scenario: MockBackend.Scenario = .demo, latency: Double = 0, syncDelay: Double? = nil, cachedInbox: Bool = false
    ) async {
        backend = MockBackend(scenario: scenario, latency: latency, syncDelay: syncDelay, cachedInbox: cachedInbox)
        defaults = UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        store.advanceTiming = .immediate
        await store.start()
        await eventually("first state") { self.store.state.foreground }
    }

    private func item(_ requestId: String) throws -> InboxItem {
        try XCTUnwrap(store.state.inbox.first { $0.requestId == requestId })
    }

    // MARK: note visits

    func testOnlyTheOpenFullAskHasAVisit() async throws {
        await make(.notes)
        let note = try item("req-note-interject"), question = try item("req-migration")
        store.openFromList(note.id)
        XCTAssertEqual(store.noteVisit(for: note.id)?.members, [note])
        XCTAssertNil(store.noteVisit(for: question.id))
        store.openFromList(question.id)
        XCTAssertEqual(store.noteVisit(for: question.id)?.members, [question])
        store.openFromList(note.id)
        store.inboxPath = []
        XCTAssertNil(store.noteVisit)
    }

    func testAPushCreatesItsVisitWhenTheFullNoteArrives() async {
        await make()
        let note = groupNote("pushed", macId: MockData.homeMacId)
        store.openNotification(macId: note.macId, rid: note.requestId, kind: "ask")
        XCTAssertEqual(store.inboxPath, [note.id])
        XCTAssertNil(store.noteVisit)
        var summary = note
        summary.view = nil
        await backend.replaceInboxForTest([summary])
        await eventually { self.store.item(id: note.id) == summary }
        XCTAssertNil(store.noteVisit)
        await backend.replaceInboxForTest([note])
        await eventually { self.store.item(id: note.id) == note }
        XCTAssertEqual(store.noteVisit(for: note.id)?.lastReadable, note)
    }

    func testSingleVisitRefreshesItsMemberAndKeepsTheEndedCardUntilPop() async throws {
        await make(.notes)
        var note = try item("req-note-interject")
        let question = try item("req-migration")
        store.openFromList(note.id)
        note.unread = false
        note.view?.ask?.replyMode = "wake"
        await backend.replaceInboxForTest([note, question])
        await eventually { self.store.noteVisit?.members == [note] }
        await backend.simulateFinishedElsewhere(requestId: question.requestId, macId: question.macId)
        await backend.simulateFinishedElsewhere(requestId: note.requestId, macId: note.macId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(note.id) == true && self.store.item(id: note.id) == nil }
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.noteVisit?.lastReadable, note)
        XCTAssertEqual(store.displayItem(id: note.id), note)
        XCTAssertNotNil(store.endedNotice(for: note.id))

        store.inboxPath = [note.id]
        await backend.setForeground(false)
        await eventually { !self.store.state.foreground }
        XCTAssertEqual(store.noteVisit(for: note.id)?.terminalIDs, [note.id])
        XCTAssertEqual(store.noteVisit?.lastReadable, note)
        store.inboxPath = []
        XCTAssertNil(store.noteVisit)
        XCTAssertNil(store.displayItem(id: note.id))
    }

    func testVisitAdmitsANewcomerAndKeepsTheReplyBeingWritten() async throws {
        await make(.noteInterject)
        let opener = groupNote("opener", at: 1, macId: MockData.homeMacId)
        let second = groupNote("second", at: 2, macId: opener.macId)
        let third = groupNote("third", at: 3, macId: opener.macId)
        await backend.replaceInboxForTest([opener])
        await eventually { self.store.item(id: opener.id) == opener }
        store.openFromList(opener.id)
        await backend.replaceInboxForTest([second, opener])
        await eventually { self.store.item(id: second.id) == second }
        XCTAssertEqual(store.noteVisit?.members, [opener, second])
        XCTAssertEqual(store.noteVisit?.expandedID, second.id)
        let composer = try XCTUnwrap(store.composer(for: second))
        composer.setText("Keep writing here", question: 0)
        await backend.replaceInboxForTest([third, second, opener])
        await eventually { self.store.item(id: third.id) == third }
        XCTAssertEqual(store.noteVisit(for: opener.id)?.members, [opener, second, third])
        XCTAssertEqual(store.noteVisit?.expandedID, second.id)
        await backend.simulateFinishedElsewhere(requestId: second.requestId, macId: second.macId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(second.id) == true }
        XCTAssertEqual(store.noteVisit?.members, [opener, third])
        XCTAssertNil(store.noteVisit?.expandedID)
    }

    func testOpeningAnotherLiveMemberKeepsTheVisitSlotQueueAndReadingPosition() async throws {
        await make(.notesPage)
        let anchor = try item("req-note-group-1"), middle = try item("req-note-group-2"), newest = try item("req-note-group-3")
        store.openNotification(macId: middle.macId, rid: middle.requestId, kind: "ask")
        XCTAssertEqual(store.inboxPath, [middle.id])
        XCTAssertEqual(store.noteVisit?.expandedID, newest.id)
        store.openNoteSlot(anchor.id)
        let position = RequestReadPosition(anchor: anchor.id, distance: 5, fallback: 100)
        store.saveRequestReadPosition(position, for: middle.id)
        let queue = store.requestNavigation
        XCTAssertEqual(queue?.ids, [try item("req-migration").id, anchor.id])
        store.openFromList(anchor.id)
        store.open(macId: newest.macId, requestId: newest.requestId)
        store.tab = .agents
        store.openNotification(macId: anchor.macId, rid: anchor.requestId, kind: "ask")
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertEqual(store.inboxPath, [middle.id])
        XCTAssertEqual(store.noteVisit?.expandedID, anchor.id)
        XCTAssertEqual(store.requestReadPosition(for: middle.id), position)
        XCTAssertEqual(store.requestNavigation, queue)
        XCTAssertEqual(store.pendingCount, 4)
    }

    func testNotificationForANewSessionNoteCanLeaveAnEndedVisit() async throws {
        await make(.notesPage)
        let opener = try item("req-note-group-1")
        store.openFromList(opener.id)
        for card in try XCTUnwrap(store.noteVisit).members {
            await backend.simulateFinishedElsewhere(requestId: card.requestId, macId: card.macId)
        }
        await eventually { self.store.endedNotice(for: opener.id) != nil && self.store.noteVisit?.isEmpty == true }
        await backend.simulateNoteArrival()
        await eventually { self.store.state.inbox.contains { $0.requestId == "req-note-group-5" } }
        XCTAssertTrue(try XCTUnwrap(store.noteVisit).isEmpty)
        let newcomer = try item("req-note-group-5")
        store.openNotification(macId: newcomer.macId, rid: newcomer.requestId, kind: "note")
        XCTAssertEqual(store.noteVisit?.id, newcomer.id)
        XCTAssertEqual(store.noteVisit?.members, [newcomer])
        XCTAssertNil(store.endedNotice(for: newcomer.id))
    }

    func testArrivalOnTheVisibleNotePageIsAlreadyCovered() async throws {
        await make(.notesPage)
        store.openFromList(try item("req-note-group-1").id)
        await backend.simulateNoteArrival()
        await backend.simulateArrival(sessionTitle: "Another request")
        await eventually { self.store.noteVisit?.members.count == 4 && !self.store.requestArrivals.isEmpty }
        let other = try XCTUnwrap(store.state.inbox.first { $0.sessionTitle == "Another request" })
        XCTAssertEqual(store.requestArrivals.map(\.id), [other.id])
    }

    // MARK: inbox lists

    func testTheInboxIsGroupedByProjectOnEachMac() async {
        await make()
        let sections = store.inboxSections()
        XCTAssertEqual(sections.count, 2)
        let home = sections.first { $0.macId == MockData.homeMacId }
        let office = sections.first { $0.macId == MockData.officeMacId }
        XCTAssertEqual(home?.projectName, "HumanInLoop")
        XCTAssertEqual(home?.items.count, 3)
        XCTAssertEqual(office?.projectName, "relay")
        XCTAssertEqual(office?.items.count, 2)
        // Newest first inside a group; the most recently active group comes first.
        XCTAssertEqual(home?.items.map(\.requestId), ["req-permission", "req-migration", "req-next"])
        XCTAssertEqual(sections.first?.id, home?.id)
    }

    func testSyncedRequestsKeepTheirCreationTimeBeforeFullContentArrives() async throws {
        await make()
        var request = try item("req-migration")
        request.summary.createdAt = 1_700_000_000_125
        request.view = nil
        request.receivedAt = Date(timeIntervalSince1970: 1_700_003_600)
        XCTAssertEqual(request.createdAt.timeIntervalSince1970, 1_700_000_000.125, accuracy: 0.0001)
    }

    func testInboxSortsByCreationWhenOlderRequestsArriveLater() async {
        await make()
        var requests = store.state.inbox
        let received = Date()
        for index in requests.indices {
            requests[index].receivedAt = received.addingTimeInterval(Double(index))
        }
        await backend.replaceInboxForTest(requests)
        await eventually { self.store.state.inbox == requests }
        assertInboxCreationOrder()
    }

    func testInboxSortsByCreationWhenSnapshotRequestsArriveTogether() async {
        await make()
        let received = Date()
        let requests = store.state.inbox.reversed().map { item in
            var item = item
            item.receivedAt = received
            item.view = nil
            return item
        }
        await backend.replaceInboxForTest(requests)
        await eventually { self.store.state.inbox == requests }
        assertInboxCreationOrder()
    }

    private func assertInboxCreationOrder(file: StaticString = #filePath, line: UInt = #line) {
        let sections = store.inboxSections()
        XCTAssertEqual(sections.map(\.macId), [MockData.homeMacId, MockData.officeMacId], file: file, line: line)
        XCTAssertEqual(sections.first?.items.map(\.requestId), ["req-permission", "req-migration", "req-next"], file: file, line: line)
        XCTAssertEqual(sections.last?.items.map(\.requestId), ["req-select", "req-stop"], file: file, line: line)
        XCTAssertEqual(sections.first?.latest, sections.first?.items.first?.createdAt, file: file, line: line)
        XCTAssertEqual(store.inboxSections(filter: .asks).first?.items.map(\.requestId), ["req-migration", "req-next"], file: file, line: line)
    }

    func testTheSameProjectOnTwoMacsStaysSeparate() async {
        await make()
        await backend.simulateArrival(macId: MockData.officeMacId)
        await eventually { self.store.state.inbox.count == 6 }
        let sections = store.inboxSections()
        XCTAssertEqual(sections.count, 3)
        XCTAssertEqual(Set(sections.map(\.id)).count, 3)
    }

    func testFiltersNarrowTheInbox() async {
        await make()
        XCTAssertEqual(store.inboxItems(filter: .all).count, 5)
        XCTAssertEqual(store.inboxItems(filter: .mac(MockData.officeMacId)).map(\.requestId).sorted(), ["req-select", "req-stop"])
        XCTAssertEqual(store.inboxItems(filter: .asks).count, 3)
        XCTAssertEqual(store.inboxItems(filter: .confirms).count, 2)
        store.filter = .confirms
        XCTAssertEqual(store.inboxItems().count, 2)
    }

    func testCountsAndDrafts() async throws {
        await make()
        XCTAssertEqual(store.pendingCount, 5)
        XCTAssertEqual(store.unreadCount, 2)
        let migration = try item("req-migration")
        XCTAssertFalse(store.hasDraft(for: migration))
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.toggle(question: 0, option: 0)
        XCTAssertTrue(store.hasDraft(for: migration))
        XCTAssertTrue(store.composer(for: migration) === composer, "the same form is reused while the request is around")
    }

    func testNextPendingPrefersTheOldestUnreadRequest() async throws {
        await make()
        // Both req-permission (-40s) and req-migration (-95s) are unread; the oldest unread wins.
        XCTAssertEqual(store.nextPending(after: nil)?.requestId, "req-migration")
        XCTAssertEqual(store.nextPending(after: try item("req-select").id)?.requestId, "req-migration")
        // Once the oldest unread is excluded, the next oldest unread is chosen.
        XCTAssertEqual(store.nextPending(after: try item("req-migration").id)?.requestId, "req-permission")
        XCTAssertEqual(store.nextPending(after: try item("req-permission").id)?.requestId, "req-migration")
        // Without unread requests the newest one is offered.
        for pending in store.state.inbox { await backend.markSeen(macId: pending.macId, requestId: pending.requestId) }
        await eventually { self.store.unreadCount == 0 }
        XCTAssertEqual(store.nextPending(after: nil)?.requestId, "req-permission")
        XCTAssertEqual(store.nextPending(after: try item("req-permission").id)?.requestId, "req-migration")
    }

    func testOpeningMarksTheRequestSeen() async throws {
        await make()
        let migration = try item("req-migration")
        XCTAssertTrue(migration.unread)
        await store.opened(migration)
        await eventually { self.store.unreadCount == 1 }
        let seen = await backend.seen
        XCTAssertEqual(seen, ["req-migration"])
    }

    // MARK: answering

    func testSendingAnAnswerMovesTheRequestIntoTheHistory() async throws {
        await make()
        let migration = try item("req-migration")
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.toggle(question: 0, option: 0)
        composer.setText("watch the replica lag", question: 2)
        try await store.send(composer, item: migration)

        await eventually("request leaves the inbox") { self.store.state.inbox.contains { $0.requestId == "req-migration" } == false }
        await eventually("history updated") { self.store.history.first?.id == migration.id }
        let submissions = await backend.submissions
        XCTAssertEqual(submissions.count, 1)
        XCTAssertEqual(submissions[0].action, "send")
        XCTAssertEqual(submissions[0].answers, [AnswerItem(q: 0, sel: [0]), AnswerItem(q: 2, text: "watch the replica lag")])
        XCTAssertEqual(store.history.first?.outcome, .answered)
        XCTAssertFalse(composer.isSending)
    }

    func testAttachmentsAreUploadedBeforeTheAnswer() async throws {
        await make()
        let migration = try item("req-migration")
        let composer = try XCTUnwrap(store.composer(for: migration))
        try composer.addAttachment(name: "a.png", mime: "image/png", data: Data([1, 2]), isImage: true, question: 2)
        try composer.addAttachment(name: "b.txt", mime: "text/plain", data: Data([3]), isImage: false, question: 2)
        try await store.send(composer, item: migration)

        let uploads = await backend.uploads
        XCTAssertEqual(uploads.map(\.name), ["a.png", "b.txt"])
        let answer = await backend.submissions.first?.answers.first
        XCTAssertEqual(answer?.q, 2)
        XCTAssertEqual(answer?.images.count, 1)
        XCTAssertEqual(answer?.files.count, 1)
        XCTAssertNotEqual(answer?.images, answer?.files)
    }

    func testNotesTravelWithTheAnswerAndAreKeptInTheHistory() async throws {
        await make()
        let select = try item("req-select")
        // The sample requests come from a Mac that offers no notes: the form is made over a copy that does.
        var ask = try XCTUnwrap(select.view?.ask)
        ask.annotatable = true
        let composer = AnswerComposer(key: select.id, ask: ask, drafts: store.drafts)
        composer.toggle(question: 0, option: 0)
        composer.addAnnotation(start: 40, end: 51, quote: "second bit", note: "b")
        composer.addAnnotation(start: 4, end: 14, quote: "first bit", note: "a")
        try await store.send(composer, item: select)

        let notes = [AnnotationItem(quote: "first bit", note: "a"), AnnotationItem(quote: "second bit", note: "b")]
        let submission = await backend.submissions.first
        XCTAssertEqual(submission?.annotations, notes, "in reading order")
        XCTAssertEqual(submission?.answers.first?.sel, [0])
        await eventually("the history has the request") { self.store.history.first?.id == select.id }
        XCTAssertEqual(store.history.first?.annotations, notes)
    }

    func testANoteTakesAnnotationsOnlyFromAMacThatRoutesNoteReplies() async throws {
        await make(.notes)
        let note = try item("req-note-interject")
        XCTAssertEqual(note.view?.ask?.annotatable, false, "a client from before notes must not be invited to write on the fallback form")
        XCTAssertTrue(store.noteAllowsAnnotations(note))

        // The same note, kept by the phone while it is connected to a Mac that was downgraded (no `caps.notes`).
        var downgraded = note
        downgraded.macId = MockData.officeMacId
        XCTAssertFalse(store.state.macs.first { $0.id == downgraded.macId }?.caps.notes ?? true)
        XCTAssertFalse(store.noteAllowsAnnotations(downgraded))

        // A question is not a note, whatever its Mac offers.
        XCTAssertFalse(store.noteAllowsAnnotations(try item("req-select")))
    }

    func testAnAnswerWithoutNotesSendsNone() async throws {
        await make()
        let select = try item("req-select")
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        let submission = await backend.submissions.first
        XCTAssertEqual(submission?.annotations, [])
        await eventually("the history has the request") { self.store.history.first?.id == select.id }
        XCTAssertEqual(store.history.first?.annotations, [])
    }

    func testCancellingSendsTheCancelAction() async throws {
        await make()
        let migration = try item("req-migration")
        try await store.cancel(migration)
        await eventually { self.store.history.first?.outcome == .cancelled }
        let action = await backend.submissions.first?.action
        XCTAssertEqual(action, "cancel")
    }

    func testAnUnreachableMacRejectsTheAnswerAndNothingIsQueued() async throws {
        await make()
        await backend.setUnreachable([MockData.homeMacId])
        let migration = try item("req-migration")
        let composer = try XCTUnwrap(store.composer(for: migration))
        do {
            try await store.send(composer, item: migration)
            XCTFail("sending to an unreachable Mac must throw")
        } catch {
            XCTAssertEqual(error as? BackendError, .macOffline)
        }
        XCTAssertFalse(composer.isSending, "the form is usable again")
        let submissions = await backend.submissions
        XCTAssertTrue(submissions.isEmpty)
    }

    func testAFailedSubmissionCanBeRetriedOrDiscarded() async throws {
        await make()
        await backend.setFailNextSubmission(true)
        let select = try item("req-select")
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually("failed state shows") {
            if case .failed = self.store.item(id: select.id)?.state { return true }
            return false
        }
        // Discarding makes it answerable again.
        await store.discardFailure(try item("req-select"))
        await eventually { self.store.item(id: select.id)?.state == .pending }

        await backend.setFailNextSubmission(true)
        try await store.send(composer, item: try item("req-select"))
        await eventually { if case .failed = self.store.item(id: select.id)?.state { return true } else { return false } }
        try await store.retry(try item("req-select"))
        await eventually("retry goes through") { self.store.state.inbox.contains { $0.requestId == "req-select" } == false }
    }

    // MARK: confirming

    func testConfirmDecisionsCarryTheChoiceAndInput() async throws {
        await make()
        let permission = try item("req-permission")
        let composer = try XCTUnwrap(store.confirmComposer(for: permission))
        composer.select(wireIndex: 2)
        composer.input = "run the tests first"
        try await store.decide(composer, item: permission)

        await eventually { self.store.history.first?.id == permission.id }
        let submission = await backend.submissions.first
        XCTAssertEqual(submission?.wireIndex, 2)
        XCTAssertEqual(submission?.input, "run the tests first")
        XCTAssertEqual(submission?.dismiss, false)
        XCTAssertEqual(store.history.first?.confirmChoice, "拒绝")
    }

    func testDismissingAConfirmationSendsDismiss() async throws {
        await make()
        let stop = try item("req-stop")
        let composer = try XCTUnwrap(store.confirmComposer(for: stop))
        try await store.dismiss(composer, item: stop)
        await eventually { self.store.history.first?.outcome == .dismissed }
        let submission = await backend.submissions.first
        XCTAssertEqual(submission?.dismiss, true)
        XCTAssertNil(submission?.wireIndex)
    }

    func testComposersMatchTheKindOfTheRequest() async throws {
        await make()
        XCTAssertNil(store.composer(for: try item("req-permission")))
        XCTAssertNil(store.confirmComposer(for: try item("req-migration")))
    }

    // MARK: sync status

    private func engineState(_ phase: ConnectionPhase, _ links: [MacLink]) -> EngineState {
        var macs = Array(MockData.macs().prefix(links.count))
        for index in macs.indices { macs[index].link = links[index] }
        return EngineState(phase: phase, foreground: true, macs: macs)
    }

    func testSyncStatusFollowsTheBrokerAndTheMacs() {
        let connected = ConnectionPhase.connected(via: "tcp")
        XCTAssertEqual(engineState(connected, [.online, .online]).syncStatus, .upToDate)
        XCTAssertEqual(engineState(connected, [.online, .connecting]).syncStatus, .updating)
        XCTAssertEqual(engineState(connected, [.online, .macOffline]).syncStatus, .upToDate, "an offline Mac is an answer")
        XCTAssertEqual(engineState(.connecting(via: "tcp"), [.connecting]).syncStatus, .updating)
        XCTAssertEqual(engineState(.idle, [.connecting]).syncStatus, .updating)
        XCTAssertEqual(engineState(.backoff(retryAt: Date(), reason: "network"), [.brokerDown]).syncStatus, .reconnecting)
        XCTAssertEqual(engineState(.refused("no"), [.brokerDown]).syncStatus, .refused)
        XCTAssertEqual(engineState(.idle, []).syncStatus, .upToDate, "nothing paired, nothing to wait for")
    }

    func testAnEmptyListIsOnlyTrustedOnceTheMacsAnswered() {
        let connected = ConnectionPhase.connected(via: "tcp")
        XCTAssertEqual(engineState(connected, [.online]).listReadiness, .ready)
        XCTAssertEqual(engineState(connected, [.online, .connecting]).listReadiness, .loading, "one Mac is still on its way")
        XCTAssertEqual(engineState(connected, [.online, .macOffline]).listReadiness, .ready)
        XCTAssertEqual(engineState(connected, [.macOffline, .macOffline]).listReadiness, .unreachable)
        XCTAssertEqual(engineState(.backoff(retryAt: Date(), reason: "network"), [.brokerDown, .brokerDown]).listReadiness, .unreachable)
        XCTAssertEqual(engineState(.connecting(via: "tcp"), [.connecting]).listReadiness, .loading)
        XCTAssertEqual(engineState(.idle, []).listReadiness, .ready)
    }

    func testAConnectedDemoIsUpToDate() async {
        await make()
        XCTAssertEqual(store.syncStatus, .upToDate)
        XCTAssertEqual(store.listReadiness, .ready)
    }

    func testFreshlyOpenedListsAreLoadingNotEmpty() async {
        await make(.syncing)
        XCTAssertTrue(store.state.inbox.isEmpty)
        XCTAssertTrue(store.state.agents.isEmpty)
        XCTAssertEqual(store.syncStatus, .updating)
        XCTAssertEqual(store.listReadiness, .loading, "an empty list that has not heard from the Macs says nothing")
        await backend.finishSync()
        await eventually("synced") { self.store.syncStatus == .upToDate }
        XCTAssertEqual(store.listReadiness, .ready)
        XCTAssertEqual(store.state.inbox.count, 5)
    }

    func testRequestsKeptFromTheLastRunShowWhileTheMacsAreStillAnswering() async {
        await make(.syncing, cachedInbox: true)
        XCTAssertEqual(store.state.inbox.count, 5)
        XCTAssertEqual(store.syncStatus, .updating)
        XCTAssertEqual(store.listReadiness, .loading)
    }

    func testADeadBrokerIsAnAnswerNotALoad() async {
        await make(.offline)
        XCTAssertEqual(store.syncStatus, .reconnecting)
        XCTAssertEqual(store.listReadiness, .unreachable)
    }

    func testNothingPairedHasNothingToWaitFor() async {
        await make(.empty)
        XCTAssertEqual(store.syncStatus, .upToDate)
        XCTAssertEqual(store.listReadiness, .ready)
    }

    func testPullToRefreshStaysUpWhileTheListsCatchUp() async {
        await make(.syncing, syncDelay: 1.5)
        let began = Date()
        await store.refresh()
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(began), 1.2, "the spinner waits for the Macs")
        XCTAssertEqual(store.syncStatus, .upToDate)
    }

    func testPullToRefreshNeverVanishesBeforeItWasSeen() async {
        await make()
        let began = Date()
        await store.refresh()
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(began), 0.55)
    }

    // MARK: a request that is not here (yet)

    func testARequestThatIsNotHereYetIsLoadingNotUnavailable() async {
        await make(.syncing)
        let id = CachedRequest.key(MockData.homeMacId, "req-migration")
        XCTAssertNil(store.displayItem(id: id))
        XCTAssertEqual(store.missingRequest(id: id), .loading, "the Macs have not answered: it may be on its way")
        await backend.finishSync()
        await eventually("synced") { self.store.syncStatus == .upToDate }
        XCTAssertNotNil(store.displayItem(id: id), "and there it is")
        XCTAssertEqual(
            store.missingRequest(id: CachedRequest.key(MockData.homeMacId, "req-nope")), .gone,
            "the Mac has answered and does not have it"
        )
    }

    func testNothingIsSaidAboutARequestBeforeTheFirstState() {
        let idle = AppStore(
            backend: MockBackend(), drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!
        )
        XCTAssertFalse(idle.hasState)
        XCTAssertEqual(idle.missingRequest(id: CachedRequest.key(MockData.homeMacId, "req-migration")), .loading)
    }

    func testARequestOfAMacThatCannotBeReachedIsNeitherLoadingNorGone() async {
        await make(.offline)
        XCTAssertEqual(store.missingRequest(id: CachedRequest.key(MockData.homeMacId, "req-late")), .unreachable)
    }

    func testARequestOfAMacThatIsNotPairedIsGone() async {
        await make()
        XCTAssertEqual(store.missingRequest(id: CachedRequest.key("unknown-mac", "req-x")), .gone)
    }

    func testATappedNotificationKeepsWhatItSaidUntilItsPageCloses() async {
        await make(.syncing)
        let hint = NotificationHint(title: "Claude Code · relay", subtitle: "Office iMac", body: "Pin the matrix?")
        store.openNotification(macId: MockData.officeMacId, rid: "req-select", kind: "ask", hint: hint)
        let id = CachedRequest.key(MockData.officeMacId, "req-select")
        XCTAssertEqual(store.inboxPath, [id], "the page opens at once, request or not")
        XCTAssertEqual(store.hint(for: id), hint)
        store.closed(id: id)
        XCTAssertNil(store.hint(for: id))
    }

    // MARK: data use reminder

    func testTheDemoIsFarFromTheFirstGigabyteAndTheQuotaScenarioIsNearIt() async {
        await make()
        XCTAssertNil(store.trafficReminder)
        await make(.quota)
        XCTAssertEqual(store.trafficReminder, TrafficReminder(gigabytes: 1, reached: false))
    }

    func testAClosedReminderComesBackAtTheNextGigabyteAndInTheNextMonth() async {
        let gb = TrafficReminder.gigabyte
        func traffic(_ month: String, _ bytes: UInt64) -> TrafficStats {
            TrafficStats(month: month, sentBytes: bytes / 2, receivedBytes: bytes - bytes / 2)
        }
        await make(.quota)
        store.closeTrafficReminder()
        XCTAssertNil(store.trafficReminder)
        XCTAssertEqual(store.closedTrafficReminder, ClosedTrafficReminder(month: "2026-10", gigabytes: 1))

        // Past the first GB it is still the one that was closed.
        await backend.replaceTrafficForTest(traffic("2026-10", gb + gb / 4))
        await eventually { self.store.state.traffic?.brokerEstimateBytes == gb + gb / 4 }
        XCTAssertNil(store.trafficReminder)

        // Close to the second GB it is a new reminder, which closing hides in turn.
        await backend.replaceTrafficForTest(traffic("2026-10", gb + gb * 9 / 10))
        await eventually { self.store.state.traffic?.brokerEstimateBytes == gb + gb * 9 / 10 }
        XCTAssertEqual(store.trafficReminder, TrafficReminder(gigabytes: 2, reached: false))
        store.closeTrafficReminder()
        XCTAssertNil(store.trafficReminder)

        // The counters start over with the month, and so do the reminders.
        await backend.replaceTrafficForTest(traffic("2026-11", gb * 9 / 10))
        await eventually { self.store.state.traffic?.month == "2026-11" }
        XCTAssertEqual(store.trafficReminder, TrafficReminder(gigabytes: 1, reached: false))
    }

    func testClosingWhenNothingIsShownChangesNothing() async {
        await make()
        store.closeTrafficReminder()
        XCTAssertNil(store.closedTrafficReminder)
    }

    func testTheStepDecidesWhichGigabytesRemind() async {
        let gb = TrafficReminder.gigabyte
        await make(.quota)
        XCTAssertEqual(store.trafficReminderStep, .gb1, "every GB unless the reader chose otherwise")
        store.trafficReminderStep = .gb2
        XCTAssertNil(store.trafficReminder, "0.875 GB is not near 2 GB")
        await backend.replaceTrafficForTest(TrafficStats(month: "2026-10", sentBytes: gb, receivedBytes: gb * 7 / 10))
        await eventually { self.store.state.traffic?.sentBytes == gb }
        XCTAssertEqual(store.trafficReminder, TrafficReminder(gigabytes: 2, reached: false), "1.7 GB is close to 2 GB")
        store.trafficReminderStep = .off
        XCTAssertNil(store.trafficReminder)
        store.trafficReminderStep = .gb1
        XCTAssertEqual(store.trafficReminder, TrafficReminder(gigabytes: 1, reached: true), "for a 1 GB step, 1.7 GB is past the first GB")
    }

    func testTheStepAndTheClosedReminderAreRemembered() async {
        await make(.quota)
        store.trafficReminderStep = .gb5
        store.trafficReminderStep = .gb1
        store.closeTrafficReminder()
        let again = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        XCTAssertEqual(again.trafficReminderStep, .gb1)
        XCTAssertEqual(again.closedTrafficReminder, ClosedTrafficReminder(month: "2026-10", gigabytes: 1))
        again.trafficReminderStep = .gb10
        XCTAssertEqual(AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults).trafficReminderStep, .gb10)
    }

    func testStoredValuesThatMeanNothingAreIgnored() async {
        await make()
        defaults.set(7, forKey: "ah.trafficReminderStep")
        defaults.set("garbage", forKey: "ah.closedTrafficReminder")
        let again = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        XCTAssertEqual(again.trafficReminderStep, .standard)
        XCTAssertNil(again.closedTrafficReminder)
    }

    // MARK: lifecycle of open requests

    func testAnOpenRequestThatFinishesElsewhereIsRemembered() async throws {
        await make()
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        XCTAssertEqual(store.inboxPath, [select.id])
        XCTAssertEqual(store.tab, .inbox)

        // Another phone answers it while the page is open. Not our own submission: that makes the app
        // move on and forget the notice, depending on whether the state update or the event comes first.
        await backend.simulateFinishedElsewhere(requestId: select.requestId, macId: select.macId, by: "Another phone")
        await eventually("finish noted") { self.store.finished[select.id] != nil }
        XCTAssertEqual(store.finished[select.id]?.outcome, .answered)
        XCTAssertEqual(store.finished[select.id]?.by, "Another phone")
        XCTAssertEqual(store.endedNotice(for: select.id)?.by, "Another phone", "its page says so")
        XCTAssertEqual(store.inboxPath, [select.id], "the page is not closed under the reader")

        // The state update and the event are separate streams: wait for the request to be gone as well.
        await eventually("request left the inbox") { self.store.item(id: select.id) == nil }
        store.closed(id: select.id)
        XCTAssertNil(store.finished[select.id], "closing the page forgets the notice")
    }

    func testAfterOurAnswerTheNextPendingRequestOpens() async throws {
        await make()
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually("moved on") { self.store.inboxPath.last != select.id && self.store.inboxPath.count == 1 }
        let next = try XCTUnwrap(store.inboxPath.last)
        XCTAssertNotEqual(next, select.id)
        XCTAssertEqual(store.item(id: next)?.state, .pending)
    }

    func testSentNoteCountsTheRemainingQuestionAndItsNoteAsOneRow() async throws {
        await make(.sessionPageMixed)
        let migration = try item("req-migration")
        store.openFromList(migration.id)
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: migration)

        await eventually("moved on to the mixed row") { self.store.sentNote != nil }
        XCTAssertEqual(store.pendingCount, 2)
        XCTAssertEqual(store.sentNote?.remaining, 1)
    }

    func testTheNextRequestTakesTheSentOnesPlaceAndTheReceiptOutlivesTheMove() async throws {
        await make()
        // Slow enough to look at each step.
        store.advanceTiming = AdvanceTiming(hold: .milliseconds(150), settle: .milliseconds(250), note: .milliseconds(500))
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        let ticks = store.sentTick
        try await store.send(composer, item: select)

        await eventually("receipt") { self.store.receipt?.from == select.id }
        XCTAssertEqual(store.receipt?.outcome, .answered)
        XCTAssertEqual(store.sentTick, ticks + 1, "the haptic comes with the receipt, not with the tap")
        XCTAssertEqual(store.inboxPath, [select.id], "the sent page stays up while its receipt shows")

        // The stack never holds the sent page and the next one together: a page dropped from under the
        // visible one shows its last frame again and hands its scroll position to the next request.
        var deepest = 1
        await eventually("moved on") {
            deepest = max(deepest, self.store.inboxPath.count)
            return self.store.inboxPath.last != select.id
        }
        let next = try XCTUnwrap(store.inboxPath.last)
        XCTAssertEqual(store.inboxPath, [next], "the next request takes the sent one's place")
        XCTAssertEqual(store.sentNote?.remaining, store.inboxRowCount)
        XCTAssertEqual(store.receipt?.from, select.id, "the receipt is still there for the page that takes over to slide in over")
        XCTAssertEqual(store.receipt?.next, next, "and says that page is the one")
        XCTAssertEqual(store.receipt?.summary?.id, select.requestId, "and it knows who asked, now that the request is closed")

        await eventually("receipt gone") { deepest = max(deepest, self.store.inboxPath.count); return self.store.receipt == nil }
        await eventually("note gone") { self.store.sentNote == nil }
        XCTAssertEqual(store.inboxPath, [next])
        XCTAssertEqual(deepest, 1, "one page for as long as the requests last")
    }

    func testTheFormUnderOurOwnReceiptDoesNotSayTheRequestEnded() async throws {
        await make()
        store.advanceTiming = AdvanceTiming(hold: .milliseconds(300), settle: .milliseconds(100), note: .milliseconds(100))
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)

        // The request has finished, but the page answers with its receipt. While that fades in over the
        // form, the form must keep saying "waiting for your Mac", not flip to "This request has ended."
        await eventually("receipt") { self.store.receipt?.from == select.id }
        XCTAssertNotNil(store.finished[select.id], "the request did finish")
        XCTAssertNil(store.endedNotice(for: select.id), "but our own submission is not an ended page")
    }

    func testLeavingThePageDuringTheReceiptCancelsTheMove() async throws {
        await make()
        store.advanceTiming = AdvanceTiming(hold: .milliseconds(200), settle: .milliseconds(50), note: .milliseconds(50))
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually("receipt") { self.store.receipt != nil }

        let other = try item("req-migration")
        store.open(macId: other.macId, requestId: other.requestId)
        XCTAssertNil(store.receipt, "going elsewhere on purpose ends the show")
        try await Task.sleep(for: .milliseconds(350))
        XCTAssertEqual(store.inboxPath, [other.id], "the pending move must not drag the reader away again")
        XCTAssertNil(store.sentNote)
    }

    func testWithAutoAdvanceOffTheListComesBack() async throws {
        await make()
        store.autoAdvance = false
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually("popped") { self.store.inboxPath.isEmpty }
    }

    func testAnEndedPageKeepsShowingTheRequestWithANotice() async throws {
        await make()
        let select = try item("req-select")
        store.open(macId: select.macId, requestId: select.requestId)
        // Not our own submission (that makes the app move on): another phone answers it.
        await backend.simulateFinishedElsewhere(requestId: select.requestId, macId: select.macId)
        await eventually("request left the inbox") { self.store.item(id: select.id) == nil }
        await eventually("finish noted") { self.store.finished[select.id] != nil }
        XCTAssertEqual(store.displayItem(id: select.id)?.requestId, "req-select", "the page still has its request")
    }

    func testClosingAFormSavesTheDraftButKeepsItWhileThePendingRequestExists() async throws {
        await make()
        let migration = try item("req-migration")
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.setText("draft", question: 2)
        store.closed(id: migration.id)
        XCTAssertEqual(store.drafts.draft(key: migration.id)?.answers[2].text, "draft")
    }

    func testANewRequestRaisesAnAnimationAndAHapticTickWithoutABanner() async throws {
        await make()
        let before = store.arrivalTick
        await backend.simulateArrival()
        await eventually("tick") { self.store.arrivalTick == before + 1 }
        await eventually("animation") { self.store.requestArrivals.count == 1 }
        XCTAssertEqual(store.requestArrivals.first?.macId, MockData.homeMacId)
        XCTAssertNil(store.banner)
    }

    func testTheInitialInboxSnapshotDoesNotReplayExistingRequests() async {
        await make()
        XCTAssertEqual(store.pendingCount, 5)
        XCTAssertEqual(store.arrivalTick, 0)
        XCTAssertTrue(store.requestArrivals.isEmpty)
    }

    func testConcurrentArrivalsRemainIndependentAndKeepTheirRequestMetadata() async throws {
        await make()
        let before = store.arrivalTick
        await backend.simulateArrival(sessionTitle: "Review the release notes")
        await eventually("tick") { self.store.arrivalTick == before + 1 }
        await backend.simulateArrival(sessionTitle: "Check permissions")
        await eventually("both animations") { self.store.requestArrivals.count == 2 }
        XCTAssertEqual(Set(store.requestArrivals.map(\.id)).count, 2)
        let names = store.requestArrivals.compactMap { store.item(id: $0.id)?.sessionTitle }
        XCTAssertEqual(Set(names), ["Review the release notes", "Check permissions"])
        let first = try XCTUnwrap(store.requestArrivals.first)
        store.finishRequestArrival(id: first.id)
        XCTAssertEqual(store.requestArrivals.count, 1)
        XCTAssertEqual(store.pendingCount, 7, "animation completion must not handle or read a question")
        XCTAssertTrue(try XCTUnwrap(store.item(id: first.id)).unread)
    }

    func testTheInboxNamesARequestBySessionTitleElseByAgent() async throws {
        await make()
        let titled = try item("req-migration")
        XCTAssertEqual(titled.sessionTitle, "Plan the users table migration")
        XCTAssertEqual(titled.displayTitle, "Plan the users table migration")
        let plain = try item("req-select")
        XCTAssertNil(plain.sessionTitle)
        XCTAssertEqual(plain.displayTitle, "Claude Code")
        // What the engine keeps for the list wins nothing over the full view: they say the same.
        XCTAssertEqual(titled.summary.sessionTitle, titled.view?.sessionTitle)
    }

    func testNoBannerWhileTheAppIsInTheBackground() async throws {
        await make()
        await store.setForeground(false)
        await eventually { self.store.state.foreground == false }
        let before = store.arrivalTick
        await backend.simulateArrival()
        await eventually { self.store.state.inbox.count == 6 }
        XCTAssertEqual(store.arrivalTick, before)
        XCTAssertNil(store.banner)
        XCTAssertTrue(store.requestArrivals.isEmpty)
    }

    func testTheAnimationDisappearsWhenItsRequestFinishes() async throws {
        await make()
        await backend.simulateArrival()
        await eventually { !self.store.requestArrivals.isEmpty }
        let arrived = try XCTUnwrap(store.state.inbox.first { $0.requestId.hasPrefix("req-live") })
        let composer = try XCTUnwrap(store.composer(for: arrived))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: arrived)
        await eventually("animation cleared") { self.store.requestArrivals.isEmpty }
    }

    func testOpeningTheRequestCancelsOnlyItsOwnAnimation() async throws {
        await make()
        await backend.simulateArrival()
        await backend.simulateArrival()
        await eventually { self.store.requestArrivals.count == 2 }
        let first = try XCTUnwrap(store.requestArrivals.first)
        store.open(macId: first.macId, requestId: first.requestId)
        XCTAssertEqual(store.requestArrivals.count, 1)
        XCTAssertNotEqual(store.requestArrivals.first?.id, first.id)
    }

    func testArrivalBeforeTheInboxStateIsReleasedWhenTheRequestBecomesKnown() async {
        await make()
        await backend.simulateArrival(eventBeforeState: true)
        await eventually { self.store.requestArrivals.count == 1 }
        XCTAssertNotNil(store.item(id: store.requestArrivals[0].id))
        XCTAssertNil(store.banner)
    }

    func testPermissionAndStopRequestsEachOwnAnArrival() async {
        await make()
        await backend.simulateArrival(kind: "permission")
        await backend.simulateArrival(kind: "stop")
        await eventually { self.store.requestArrivals.count == 2 }
        let requests = store.requestArrivals.compactMap { store.item(id: $0.id)?.view }
        XCTAssertEqual(requests.map(\.kind), ["confirm", "confirm"])
        XCTAssertEqual(Set(requests.compactMap { $0.confirm?.title }), ["允许运行这条命令吗？", "Agent 想结束本轮工作"])
    }

    func testLeavingTheForegroundClearsAnimationsWithoutReplayingOnReturn() async {
        await make()
        await backend.simulateArrival()
        await eventually { self.store.requestArrivals.count == 1 }
        await store.setInactive()
        XCTAssertTrue(store.requestArrivals.isEmpty)
        await store.setForeground(true)
        await eventually { self.store.state.foreground }
        XCTAssertTrue(store.requestArrivals.isEmpty)
        XCTAssertEqual(store.pendingCount, 6)
    }

    func testAnArrivalQueuedBeforeReactivationDoesNotAnimateOrVibrateAfterwards() async {
        await make()
        let observedAt = ContinuousClock.now
        await store.setInactive()
        await store.setForeground(true)
        await backend.simulateArrival(observedAt: observedAt)
        await eventually("the queued request is still stored") { self.store.pendingCount == 6 }
        await backend.simulateArrival()
        await eventually("the genuinely live arrival") { self.store.arrivalTick == 1 }
        XCTAssertEqual(store.requestArrivals.map(\.requestId), ["req-live-2"])
        XCTAssertEqual(store.pendingCount, 7)
    }

    func testRepeatedForegroundUpdatesDoNotSuppressAnArrivalFromTheCurrentStay() async {
        await make()
        let observedAt = ContinuousClock.now
        await store.setForeground(true)
        await backend.simulateArrival(observedAt: observedAt)
        await eventually { self.store.requestArrivals.count == 1 }
        XCTAssertEqual(store.arrivalTick, 1)
    }

    func testAnArrivalWhileInactiveIsNotReplayedWhenTheAppReturns() async {
        await make()
        await store.setInactive()
        await backend.simulateArrival()
        await eventually { self.store.pendingCount == 6 }
        await store.setForeground(true)
        await backend.simulateArrival()
        await eventually { self.store.arrivalTick == 1 }
        XCTAssertEqual(store.requestArrivals.map(\.requestId), ["req-live-2"])
    }

    // MARK: Macs and pairing

    func testPairingWalksThroughTheStages() async throws {
        await make(.empty)
        XCTAssertFalse(store.hasPairedMacs)
        await store.startPairing(code: "ahpair1.eyJ9")
        await eventually(timeout: 5, "done") {
            if case .done? = self.store.state.pairing?.stage { return true }
            return false
        }
        XCTAssertEqual(store.state.pairing?.sas, "428 913")
        XCTAssertEqual(store.macs.count, 1)
        await store.finishPairing()
        await eventually { self.store.state.pairing == nil }
    }

    func testAGarbledPairingCodeFailsRightAway() async {
        await make(.empty)
        await store.startPairing(code: "hello")
        await eventually { self.store.state.pairing?.stage == .failed(.invalidCode) }
        XCTAssertFalse(store.hasPairedMacs)
    }

    func testCancellingPairingClearsTheState() async {
        await make(.empty, latency: 0.05)
        await store.startPairing(code: "ahpair1.eyJ9")
        await eventually { self.store.state.pairing != nil }
        await store.cancelPairing()
        await eventually { self.store.state.pairing == nil }
        try? await Task.sleep(for: .milliseconds(500))
        XCTAssertFalse(store.hasPairedMacs, "a cancelled pairing never completes")
        XCTAssertNil(store.state.pairing)
    }

    func testUnpairingRemovesTheMacAndItsRequests() async throws {
        await make()
        let office = try XCTUnwrap(store.macs.first { $0.id == MockData.officeMacId })
        await store.unpair(office)
        await eventually { self.store.macs.count == 1 }
        XCTAssertEqual(store.state.inbox.count, 3)
        // The banner comes from the event that follows the state update.
        await eventually("warning banner") { self.store.banner?.kind == .warning }
    }

    func testRenamingAMacShowsTheAliasInTheInbox() async throws {
        await make()
        let home = try XCTUnwrap(store.macs.first { $0.id == MockData.homeMacId })
        await store.rename(home, to: "Desk")
        await eventually { self.store.macs.first { $0.id == MockData.homeMacId }?.name == "Desk" }
        XCTAssertEqual(try item("req-migration").macName, "Desk")
        await store.rename(try XCTUnwrap(store.macs.first { $0.id == MockData.homeMacId }), to: "  ")
        await eventually { self.store.macs.first { $0.id == MockData.homeMacId }?.name == "Home MacBook Pro" }
    }

    // MARK: history and settings

    func testHistoryCanBeDeletedAndCleared() async throws {
        await make()
        await eventually { self.store.history.count == 2 }
        let first = try XCTUnwrap(store.history.first)
        await store.deleteHistory(id: first.id)
        await eventually { self.store.history.count == 1 }
        await store.clearHistory()
        await eventually { self.store.history.isEmpty }
    }

    func testAutoAdvanceIsRemembered() async {
        await make()
        XCTAssertTrue(store.autoAdvance)
        store.autoAdvance = false
        let again = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        XCTAssertFalse(again.autoAdvance)
    }
}

extension MockBackend {
    func replaceInboxForTest(_ items: [InboxItem]) {
        state.inbox = items
        publish()
    }

    fileprivate func replaceTrafficForTest(_ traffic: TrafficStats) {
        state.traffic = traffic
        publish()
    }
}
