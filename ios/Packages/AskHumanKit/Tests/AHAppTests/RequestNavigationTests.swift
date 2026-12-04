import XCTest
@testable import AHCore
import AHMock
import AHStore
import AHProtocol

@MainActor
final class RequestNavigationTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!

    private func make(latency: Double = 0) async {
        backend = MockBackend(scenario: .demo, latency: latency)
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: "ah-navigation-" + UUID().uuidString)!)
        store.advanceTiming = .immediate
        await store.start()
        await eventually { self.store.state.foreground && self.store.pendingCount == 5 }
    }

    private func item(_ rid: String) throws -> InboxItem {
        try XCTUnwrap(store.state.inbox.first { $0.requestId == rid })
    }

    func testQueueKeepsOrderAndSkipsEndedAnchorsWithoutWrapping() {
        var queue = RequestNavigation(filter: .all, ids: ["home/same", "office/same", "home/third"], current: "office/same")
        queue.append(["home/third", "home/new", "home/new"])
        XCTAssertEqual(queue.ids, ["home/same", "office/same", "home/third", "home/new"])
        let live: Set<String> = ["home/same", "home/new"]
        XCTAssertEqual(queue.neighbor(of: "office/same", direction: -1, live: live), "home/same")
        XCTAssertEqual(queue.neighbor(of: "office/same", direction: 1, live: live), "home/new")
        XCTAssertNil(queue.neighbor(of: "home/new", direction: 1, live: live))
        XCTAssertNil(queue.neighbor(of: "home/same", direction: -1, live: live))
    }

    func testMembersFoldAtThePageEntryAndAliasArrivalsDoNotAppendAnotherPosition() {
        var queue = RequestNavigation(filter: .all, ids: ["late", "before", "anchor", "after"], current: "late")
        queue.registerPage("anchor", members: ["anchor", "late"])
        queue.registerPage("late", members: ["anchor", "late", "new"])
        queue.append(["new", "late", "other"])
        XCTAssertEqual(queue.ids, ["before", "anchor", "after", "other"])
        let live: Set<String> = ["before", "anchor", "new", "after"]
        XCTAssertEqual(queue.neighbor(of: "late", direction: -1, live: live), "before")
        XCTAssertEqual(queue.neighbor(of: "new", direction: 1, live: live), "after")
        XCTAssertEqual(queue.neighbor(of: "before", direction: 1, live: live), "anchor")
    }

    func testPageRemainsReachableUntilItsLastMemberLeaves() {
        var queue = RequestNavigation(filter: .all, ids: ["before", "anchor", "after"], current: "anchor")
        queue.registerPage("anchor", members: ["anchor", "middle", "last"])
        let surviving: Set<String> = ["before", "last", "after"]
        XCTAssertEqual(queue.neighbor(of: "before", direction: 1, live: surviving), "last")
        XCTAssertEqual(queue.neighbor(of: "last", direction: -1, live: surviving), "before")
        let ended: Set<String> = ["before", "after"]
        XCTAssertEqual(queue.neighbor(of: "before", direction: 1, live: ended), "after")
        XCTAssertEqual(queue.neighbor(of: "last", direction: 1, live: ended), "after")
        XCTAssertEqual(queue.ids, ["before", "anchor", "after"])
    }

    func testListEntryCapturesFilterAndAppendsOnlyMatchingArrivals() async throws {
        await make()
        store.filter = .asks
        let original = store.inboxSections().flatMap { $0.items.map(\.id) }
        store.inboxPath = [try item("req-migration").id]
        XCTAssertEqual(store.requestNavigation?.filter, .asks)
        XCTAssertEqual(store.requestNavigation?.ids, original)
        await backend.simulateArrival(kind: "permission")
        await eventually { self.store.pendingCount == 6 }
        XCTAssertEqual(store.requestNavigation?.ids, original)
        await backend.simulateArrival(sessionTitle: "A new question")
        await eventually { self.store.requestNavigation?.ids.count == original.count + 1 }
        XCTAssertEqual(Array(try XCTUnwrap(store.requestNavigation).ids.prefix(original.count)), original)
        XCTAssertEqual(store.item(id: try XCTUnwrap(store.requestNavigation?.ids.last))?.sessionTitle, "A new question")
        let seen = await backend.seen
        XCTAssertTrue(seen.isEmpty, "assembling a queue never marks its neighbors read")
    }

    func testPickingFromAListThatStaysOnScreenBuildsTheQueueAgainFromWhatTheListShowsNow() async throws {
        await make()
        let migration = try item("req-migration")
        store.inboxPath = [migration.id]
        XCTAssertEqual(store.requestNavigation?.filter, .all)
        // Two columns: the list stays up while a request is open, so it can be narrowed and picked from.
        store.filter = .asks
        let shown = store.inboxSections().flatMap { $0.items.map(\.id) }
        let target = try XCTUnwrap(shown.first { $0 != migration.id })
        store.openFromList(target)
        XCTAssertEqual(store.inboxPath, [target], "picking replaces the open request, it does not stack")
        XCTAssertEqual(store.requestNavigation?.filter, .asks)
        XCTAssertEqual(store.requestNavigation?.ids, shown)
        let seen = await backend.seen
        XCTAssertTrue(seen.isEmpty, "building the queue never marks anything read; only a page that is shown does")
        // Picking the open one again changes nothing.
        let queue = store.requestNavigation
        store.openFromList(target)
        XCTAssertEqual(store.requestNavigation, queue)
        XCTAssertEqual(store.inboxPath, [target])
    }

    func testPickingFromTheListEndsTheShowOfARequestJustSent() async throws {
        await make()
        let select = try item("req-select")
        store.inboxPath = [select.id]
        store.advanceTiming = AdvanceTiming(hold: .seconds(30), settle: .zero, note: .zero)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually { self.store.receipt != nil }
        let other = try XCTUnwrap(store.state.inbox.first { $0.id != select.id && $0.state == .pending })
        store.openFromList(other.id)
        XCTAssertNil(store.receipt, "going to another request on purpose ends the receipt")
        XCTAssertEqual(store.inboxPath, [other.id])
        XCTAssertEqual(store.requestNavigation?.ids.contains(other.id), true)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(store.inboxPath, [other.id], "the move that was pending must not drag the reader away again")
    }

    func testArrowsFoldUnvisitedNotesWhenTheirFullViewsArriveAndUseTheSurvivingAnchor() async throws {
        await make()
        let mac = MockData.homeMacId
        let anchor = groupNote("first", at: 1, macId: mac)
        let middle = groupNote("z-middle", at: 3, macId: mac)
        let last = groupNote("a-last", at: 4, macId: mac)
        var question = groupNote("question", at: 2, macId: mac, agentKey: "codex:other-session")
        question.view?.ask?.isNote = false
        let items = [last, middle, question, anchor]
        var summaries = items
        for index in [0, 1, 3] { summaries[index].view = nil }
        await backend.replaceInboxForTest(summaries)
        await eventually { self.store.state.inbox == summaries }
        store.openFromList(question.id)
        XCTAssertEqual(store.requestNavigation?.ids, summaries.map(\.id))

        await backend.replaceInboxForTest(items)
        await eventually { self.store.requestNavigation?.ids == [question.id, anchor.id] }
        store.switchRequest(from: question.id, direction: 1)
        XCTAssertEqual(store.noteVisit?.id, anchor.id)
        XCTAssertEqual(store.noteVisit?.expandedID, last.id)
        store.switchRequest(from: anchor.id, direction: -1)
        await backend.simulateFinishedElsewhere(requestId: anchor.requestId, macId: mac)
        await eventually { self.store.item(id: anchor.id) == nil }
        store.switchRequest(from: question.id, direction: 1)
        XCTAssertEqual(store.noteVisit?.id, middle.id)
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [middle.id, last.id])
        XCTAssertNil(store.adjacentRequest(to: middle.id, direction: 1))
        XCTAssertEqual(store.adjacentRequest(to: middle.id, direction: -1), question.id)
    }

    func testExplicitEntryUsesAllRequestsEvenWhenTheListIsFiltered() async throws {
        await make()
        store.filter = .mac(MockData.officeMacId)
        let request = try item("req-migration")
        store.openNotification(macId: request.macId, rid: request.requestId, kind: "ask")
        XCTAssertEqual(store.requestNavigation?.filter, .all)
        XCTAssertEqual(store.requestNavigation?.ids.count, 5)
    }

    func testSwitchingReplacesOnePageAndKeepsDraftsAttachmentsAndReadingPositions() async throws {
        await make()
        let migration = try item("req-migration")
        store.inboxPath = [migration.id]
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.setText("Keep this draft", question: 2)
        composer.toggle(question: 0, option: 0)
        let attachment = try composer.addAttachment(name: "notes.txt", mime: "text/plain", data: Data("original".utf8), isImage: false, question: 2)
        let position = RequestReadPosition(anchor: "question-2", distance: 12, fallback: 830)
        store.saveRequestReadPosition(position, for: migration.id)
        store.switchRequest(from: migration.id, direction: 1)
        let other = try XCTUnwrap(store.inboxPath.last)
        XCTAssertEqual(store.inboxPath.count, 1)
        XCTAssertNil(store.requestReadPosition(for: other))
        store.switchRequest(from: other, direction: -1)
        XCTAssertEqual(store.inboxPath, [migration.id])
        XCTAssertEqual(store.requestReadPosition(for: migration.id), position)
        XCTAssertTrue(store.composer(for: migration) === composer)
        XCTAssertEqual(composer.answers[2].text, "Keep this draft")
        XCTAssertTrue(composer.isSelected(question: 0, option: 0))
        XCTAssertEqual(try Data(contentsOf: composer.url(of: attachment)), Data("original".utf8))
        store.inboxPath = []
        XCTAssertNil(store.requestNavigation)
        XCTAssertNil(store.requestReadPosition(for: migration.id))
    }

    func testCurrentEndedRequestKeepsItsPlaceAndNavigationSkipsOtherEndedRequests() async throws {
        await make()
        let migration = try item("req-migration"), next = try item("req-next")
        store.inboxPath = [migration.id]
        await backend.simulateFinishedElsewhere(requestId: migration.requestId, macId: migration.macId)
        await backend.simulateFinishedElsewhere(requestId: next.requestId, macId: next.macId)
        await eventually { self.store.item(id: migration.id) == nil && self.store.item(id: next.id) == nil }
        XCTAssertEqual(store.inboxPath, [migration.id])
        XCTAssertNotNil(store.displayItem(id: migration.id))
        XCTAssertEqual(store.adjacentRequest(to: migration.id, direction: 1), try item("req-select").id)
        store.switchRequest(from: migration.id, direction: 1)
        XCTAssertEqual(store.inboxPath, [try item("req-select").id])
    }

    func testBackgroundUploadAndReturningToTheSameRequestCannotTriggerOldAutoAdvance() async throws {
        await make(latency: 0.5)
        let migration = try item("req-migration")
        store.inboxPath = [migration.id]
        let composer = try XCTUnwrap(store.composer(for: migration))
        composer.setText("Send from the original request", question: 2)
        try composer.addAttachment(name: "original.txt", mime: "text/plain", data: Data([1, 2, 3]), isImage: false, question: 2)
        let send = Task { try await store.send(composer, item: migration) }
        await eventually { composer.isSending }
        store.switchRequest(from: migration.id, direction: 1)
        let other = try XCTUnwrap(store.inboxPath.last)
        store.switchRequest(from: other, direction: -1)
        try await send.value
        await eventually { self.store.item(id: migration.id) == nil }
        XCTAssertEqual(store.inboxPath, [migration.id], "a late reply must not advance a page opened after a manual switch")
        XCTAssertNil(store.receipt)
        let submission = await backend.submissions.first
        XCTAssertEqual(submission?.requestId, migration.requestId)
        XCTAssertEqual(submission?.answers.first?.text, "Send from the original request")
        XCTAssertEqual(submission?.answers.first?.files.count, 1)
    }

    func testAutomaticAdvanceStillSelectsFromTheEntireInboxAndCreatesAnAllQueue() async throws {
        await make()
        store.filter = .mac(MockData.officeMacId)
        let select = try item("req-select")
        store.inboxPath = [select.id]
        XCTAssertEqual(store.requestNavigation?.filter, .mac(MockData.officeMacId))
        let expected = try XCTUnwrap(store.nextPending(after: select.id))
        XCTAssertNotEqual(expected.macId, select.macId)
        let composer = try XCTUnwrap(store.composer(for: select))
        composer.toggle(question: 0, option: 0)
        try await store.send(composer, item: select)
        await eventually { self.store.inboxPath == [expected.id] }
        XCTAssertEqual(store.requestNavigation?.filter, .all)
        XCTAssertTrue(store.requestNavigation?.ids.contains(expected.id) == true)
    }

    func testBackgroundErrorsStayWithTheirSourceRequest() async throws {
        await make()
        let migration = try item("req-migration")
        store.inboxPath = [migration.id]
        store.switchRequest(from: migration.id, direction: 1)
        let other = try XCTUnwrap(store.inboxPath.last)
        store.reportRequestError("Upload failed", for: migration.id)
        XCTAssertEqual(store.requestErrors[migration.id], "Upload failed")
        XCTAssertNil(store.requestErrors[other])
        XCTAssertEqual(store.inboxPath, [other])
        XCTAssertEqual(store.banner?.title, migration.displayTitle)
    }
}

extension RequestNavigationTests {
    private typealias Mark = (owner: String?, name: String, y: Double, end: Double)

    private func layout(_ ids: [String], _ top: Double, _ bottom: Double, _ marks: [Mark]) -> RequestReadLayout {
        .init(members: ids, markers: ([(nil, "request-top", 0, 1800)] + marks).map {
            .init(owner: $0.owner, name: $0.name, top: $0.y, bottom: $0.end)
        }, requestTop: 0, top: top, bottom: bottom)
    }

    func testInsertedPrefixPreservesQuestionOwnerAndSignedDistance() throws {
        let q = "mac:question", n = "mac:note:0"
        let old = layout([q], 530, 830, [(q, q, 16, 1500), (q, "question-0", 412, 1100)])
        let inserted = layout([n, q], 530, 830, [(n, n, 16, 660), (n, "question-0", 40, 300),
            (q, q, 682, 2200), (q, "question-0", 1078, 1766)])
        let target = try XCTUnwrap(old.correction(to: inserted))
        XCTAssertEqual(target, .marker(.init(owner: q, anchor: "question-0", distance: 118, fallback: 530)))
        XCTAssertEqual(target.top(in: inserted, maximum: 1800), 1196)
        let placingSubquestion = layout([n, q], 530, 830, [(n, n, 16, 660), (q, q, 682, 2200)])
        XCTAssertNil(target.top(in: placingSubquestion, maximum: 1800))
        let reopenedAfterDeparture = layout([n], 0, 300, [(n, n, 16, 660)])
        XCTAssertEqual(target.top(in: reopenedAfterDeparture, maximum: 600), 530)
    }

    func testNearestSurvivingVisibleMarkerUsesItsOwnOffset() throws {
        let a = "1", b = "2", c = "3", d = "4"
        let old = layout([a,b,c,d], 568, 1287, [(a,a,0,229), (b,b,251,655), (c,c,678,987), (d,d,1009,1380)])
        let next = layout([a,c,d], 248, 967, [(a,a,0,229), (c,c,251,560), (d,d,582,953)])
        let target = try XCTUnwrap(old.correction(to: next))
        XCTAssertEqual(target, .marker(.init(owner: c, anchor: c, distance: -110, fallback: 568)))
        XCTAssertEqual(target.top(in: next, maximum: 700), 141)
        let survivorsAtTop = layout([c,d], 0, 719, [(c,c,16,325), (d,d,347,1000)])
        let leading = try XCTUnwrap(old.correction(to: survivorsAtTop))
        XCTAssertEqual(leading.top(in: survivorsAtTop, maximum: 281), 0)
    }

    func testNoVisibleSurvivorClampsTheOldAbsolutePosition() throws {
        let old = layout(["a","b"], 400, 700, [("a","a",20,900), ("b","b",922,1400)])
        let next = layout(["b"], 200, 500, [("b","b",16,700)])
        let target = try XCTUnwrap(old.correction(to: next))
        XCTAssertEqual(target, .absolute(400))
        XCTAssertEqual(target.top(in: next, maximum: 750), 400)
        XCTAssertEqual(target.top(in: next, maximum: 240), 240)
        XCTAssertEqual(target.top(in: next, maximum: 0), 0)
    }

    func testAppendBelowDoesNotReanchor() {
        let old = layout(["a","b"], 300, 700, [("a","a",16,180), ("b","b",202,950)])
        let next = layout(["a","b","c"], 301, 701, [("a","a",16,180), ("b","b",202,950), ("c","c",972,1400)])
        XCTAssertNil(old.correction(to: next))
        let single = layout(["a"], 40, 150, [("a","a",16,180)])
        XCTAssertNil(single.correction(to: old))
        let taller = layout(["a","b","c"], 301, 701, [("a","a",16,260), ("b","b",282,1030), ("c","c",1052,1480)])
        XCTAssertEqual(old.correction(to: taller), .marker(old.position))
    }
}
