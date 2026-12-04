import XCTest
import AHProtocol
import AHStore
@testable import AHCore
@testable import AHMock

@MainActor
final class MixedRequestVisitTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!
    private let mac = MockData.homeMacId

    private func note(_ id: String, at time: Int64, session: String? = "codex:session") -> InboxItem {
        groupNote(id, at: time, macId: mac, agentKey: session)
    }

    private func question(_ id: String, at time: Int64) -> InboxItem {
        pageQuestion(id, at: time, macId: mac)
    }

    private func make(_ items: [InboxItem]) async {
        backend = MockBackend(scenario: .noteGroup, latency: 0)
        await backend.replaceInboxForTest(items)
        store = AppStore(
            backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: "ah-pages-" + UUID().uuidString)!
        )
        await store.start()
        await eventually { self.store.hasState && self.store.state.inbox == items }
    }

    private func snapshot(_ items: [InboxItem]) async {
        await backend.replaceInboxForTest(items)
        await eventually { self.store.state.inbox == items }
    }

    private func finishEvent(_ item: InboxItem) async {
        let barrier = await backend.emitPageFinishForTest(item)
        await eventually { self.store.consumed[barrier] != nil }
    }

    private func check(
        _ label: String, rows expected: [[InboxItem]], visit opener: InboxItem, members: [InboxItem],
        left: InboxItem?, right: InboxItem?, file: StaticString = #filePath, line: UInt = #line
    ) {
        let inbox = store.requestPages(store.inboxItems())
        let sidebar = store.inboxSections().map { store.requestPages($0.items) }
        let expectedMembers = expected.map { $0.map(\.id) }
        let expectedMap = Dictionary(uniqueKeysWithValues: expected.flatMap { row in
            row.map { ($0.id, row.min(by: notePrecedes)!.id) }
        })
        XCTAssertEqual(inbox.rows.map { $0.members.map(\.id) }, expectedMembers, label, file: file, line: line)
        XCTAssertEqual(inbox.rowByMemberID.mapValues(\.id), expectedMap, label, file: file, line: line)
        XCTAssertEqual(sidebar.flatMap(\.rows), inbox.rows, label, file: file, line: line)
        XCTAssertEqual(store.noteVisit?.id, opener.id, label, file: file, line: line)
        XCTAssertEqual(store.noteVisit?.members.map(\.id), members.map(\.id), label, file: file, line: line)
        let previous = store.adjacentRequest(to: opener.id, direction: -1)
        let next = store.adjacentRequest(to: opener.id, direction: 1)
        XCTAssertEqual(previous, left?.id, label, file: file, line: line)
        XCTAssertEqual(next, right?.id, label, file: file, line: line)
    }

    func testSecondQuestionRemainsIndependentUntilMixedVisitCloses() async throws {
        let left = note("left", at: 70, session: nil), right = note("right", at: 10, session: nil)
        let a = note("n1", at: 30), b = note("n2", at: 40)
        let original = question("q1", at: 50), second = question("q2", at: 60)
        await make([left, b, a, right])
        store.openFromList(a.id)
        check("no question", rows: [[left], [a, b], [right]], visit: a, members: [a, b], left: left, right: right)
        let editor = try XCTUnwrap(store.composer(for: b))
        editor.setText("Draft before question", question: 0)
        let position = RequestReadPosition(anchor: b.id, distance: 5, fallback: 100)
        store.saveRequestReadPosition(position, for: a.id)

        await snapshot([left, original, b, a, right])
        check("one question folds", rows: [[left], [a, b, original], [right]], visit: a,
              members: [a, b, original], left: left, right: right)
        XCTAssertEqual(store.noteVisit?.expandedID, b.id)
        XCTAssertEqual(store.noteVisit?.reservedQuestionID, original.id)
        XCTAssertEqual(store.requestReadPosition(for: a.id), position)
        XCTAssertTrue(store.composer(for: b) === editor)
        XCTAssertEqual(editor.answers[0].text, "Draft before question")

        await snapshot([left, second, original, b, a, right])
        check("second arrives while mixed visit is open", rows: [[left], [second], [a, b, original], [right]],
              visit: a, members: [a, b, original], left: left, right: right)
        XCTAssertEqual(store.adjacentRequest(to: right.id, direction: 1), second.id)
        XCTAssertEqual(store.adjacentRequest(to: second.id, direction: -1), right.id)
        let section = try XCTUnwrap(store.inboxSections().first)
        let sidebar = store.requestPages(section.items)
        XCTAssertEqual(sidebar.rowByMemberID[original.id]?.id, a.id)
        XCTAssertEqual(sidebar.rowByMemberID[second.id]?.id, second.id)

        store.openFromList(second.id)
        check("open second and release first", rows: [[left], [second], [original], [a, b], [right]], visit: second,
              members: [second], left: left, right: original)
        XCTAssertEqual(store.noteVisit?.questionID, second.id)
        XCTAssertNil(store.noteVisit?.reservedQuestionID)
        XCTAssertNil(store.noteVisit?.expandedID)

        await finishEvent(original)
        await snapshot([left, second, b, a, right])
        check("first question leaves after switching", rows: [[left], [a, b, second], [right]], visit: second,
              members: [a, b, second], left: left, right: right)
        XCTAssertNil(store.noteVisit?.expandedID)
    }

    func testSecondQuestionLeavingKeepsOriginalReservation() async {
        let a = note("n", at: 1)
        let original = question("q1", at: 2), second = question("q2", at: 3)
        await make([original, a])
        store.openFromList(a.id)
        await snapshot([second, original, a])
        await snapshot([original, a])
        await finishEvent(second)
        check("second question leaves", rows: [[a, original]], visit: a, members: [a, original], left: nil, right: nil)
        XCTAssertEqual(store.noteVisit?.reservedQuestionID, original.id)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
    }

    func testAHeldQuestionDoesNotReserveAnotherSessionsRow() async {
        let a = note("n", at: 1)
        let original = question("q1", at: 3), second = question("q2", at: 4)
        let other = note("other-note", at: 2, session: "codex:other")
        let otherQuestion = pageQuestion("other-q", at: 5, macId: mac, agentKey: "codex:other")
        await make([otherQuestion, original, other, a])
        store.openFromList(a.id)
        await snapshot([otherQuestion, second, original, other, a])
        let projection = store.requestPages(store.state.inbox)
        XCTAssertEqual(projection.rowByMemberID[a.id]?.members, [a, original])
        XCTAssertEqual(projection.rowByMemberID[second.id]?.members, [second])
        XCTAssertEqual(projection.rowByMemberID[other.id]?.members, [other, otherQuestion])
    }

    func testSplitRestoresFormerAliasAtItsQueuePosition() async {
        let before = note("before", at: 70, session: nil), after = note("after", at: 10, session: nil)
        let neighbor = note("neighbor", at: 50, session: nil)
        let a = note("n1", at: 30), b = note("n2", at: 40)
        let original = question("q1", at: 60), second = question("q2", at: 20)
        await make([before, original, neighbor, b, a, after])
        store.openFromList(neighbor.id)
        XCTAssertEqual(store.requestNavigation?.ids, [before, neighbor, a, after].map(\.id))
        XCTAssertEqual(store.adjacentRequest(to: neighbor.id, direction: -1), before.id)
        await snapshot([before, original, neighbor, b, a, second, after])
        check("split while neighbor is open", rows: [[before], [original], [neighbor], [a, b], [second], [after]],
              visit: neighbor, members: [neighbor], left: original, right: a)
        XCTAssertEqual(store.requestNavigation?.ids, [before, original, neighbor, a, after, second].map(\.id))
        XCTAssertEqual(store.adjacentRequest(to: after.id, direction: 1), second.id)
        store.switchRequest(from: neighbor.id, direction: -1)
        XCTAssertEqual(store.inboxPath, [original.id])
        XCTAssertEqual(store.noteVisit?.members, [original])
    }

    func testSplitRestoresTheQuestionWhenItsFormerRowAnchorRetired() async {
        let neighbor = note("neighbor", at: 50, session: nil)
        let a = note("n1", at: 30), b = note("n2", at: 40)
        let original = question("q1", at: 60), second = question("q2", at: 20)
        await make([original, neighbor, b, a])
        store.openFromList(neighbor.id)
        await snapshot([original, neighbor, b])
        XCTAssertEqual(store.requestNavigation?.ids, [neighbor.id, a.id])
        XCTAssertEqual(store.adjacentRequest(to: neighbor.id, direction: 1), b.id)
        await snapshot([original, neighbor, b, second])
        check("split after former anchor retired", rows: [[original], [neighbor], [b], [second]],
              visit: neighbor, members: [neighbor], left: original, right: b)
        XCTAssertEqual(store.requestNavigation?.ids, [original, neighbor, a, second].map(\.id))
    }

    func testSplitAtALiveQuestionAnchorRestoresTheNotesWithoutMovingTheQuestion() async {
        let neighbor = note("neighbor", at: 35, session: nil)
        let a = note("n1", at: 40), b = note("n2", at: 50)
        let original = question("q1", at: 20), second = question("q2", at: 10)
        await make([b, a, neighbor, original])
        store.openFromList(neighbor.id)
        XCTAssertEqual(store.requestNavigation?.ids, [neighbor, original].map(\.id))
        await snapshot([b, a, neighbor, original, second])
        check("split at a live question anchor", rows: [[a, b], [neighbor], [original], [second]],
              visit: neighbor, members: [neighbor], left: a, right: original)
        XCTAssertEqual(store.requestNavigation?.ids, [a, neighbor, original, second].map(\.id))
    }

    func testUnadmittedQuestionTerminalCannotEndVisit() async {
        let a = note("n", at: 1)
        let original = question("q1", at: 2), second = question("q2", at: 3)
        await make([original, a])
        store.openFromList(a.id)
        await snapshot([second, original, a])
        XCTAssertEqual(store.noteVisit?.admittedIDs, [a.id, original.id])
        await snapshot([second])
        XCTAssertEqual(store.noteVisit?.members, [])
        await finishEvent(second)
        XCTAssertNil(store.endedNotice(for: a.id))
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        await finishEvent(original)
        XCTAssertNotNil(store.endedNotice(for: a.id))
        XCTAssertEqual(store.noteVisit?.terminalIDs, [original.id])
    }

    func testDefaultStoreFoldsTheQuestionAndOnlyRoutesAdmittedTerminals() async {
        let old = note("old", at: 1), a = note("n1", at: 2), b = note("n2", at: 3), original = question("q", at: 4)
        await make([original, b, a, old])
        await snapshot([original, b, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[a, b, original]])
        XCTAssertEqual(store.noteVisit?.admittedIDs, [a.id, b.id, original.id])
        XCTAssertNil(store.adjacentRequest(to: a.id, direction: -1))
        await finishEvent(old)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        await finishEvent(a)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [a.id])
        var stale = a
        stale.unread = true
        await snapshot([original, b, stale])
        XCTAssertEqual(store.noteVisit?.members, [b, original])
        XCTAssertNil(store.requestPages(store.state.inbox).rowByMemberID[a.id])
    }

    func testDefaultVisitWaitsForAFullAskAndKeepsItsQuestionAlone() async {
        let now = Date()
        let cases: [(RequestView, String?, Bool, Bool)] = [
            (MockData.migrationAsk(now: now), "cursor:session", true, true),
            (MockData.whatsNextAsk(now: now), "codex:session", true, true),
            (MockData.stopAsk(now: now), "claude:session", true, false),
            (MockData.freshProjectAsk(now: now), nil, true, false),
            (MockData.permissionConfirm(now: now), "claude:session", false, false)
        ]
        for (var view, agentKey, expectsVisit, expectsKey) in cases {
            view.agentKey = agentKey
            let item = MockData.items([(mac, "Home", view, false, 0)], now: now)[0]
            var summary = item
            summary.view = nil
            await make([summary])
            store.openNotification(macId: mac, rid: view.id, kind: view.kind)
            XCTAssertNil(store.noteVisit, view.id)

            await snapshot([item])
            let visit = store.noteVisit(for: item.id)
            if expectsVisit {
                XCTAssertEqual(visit?.id, item.id, view.id)
                XCTAssertEqual(visit?.members, [item], view.id)
                XCTAssertEqual(visit?.question, item, view.id)
                XCTAssertEqual(visit?.notes, [], view.id)
                XCTAssertEqual(visit?.key?.sessionId, expectsKey ? "session" : nil, view.id)
                XCTAssertNil(visit?.reservedQuestionID, view.id)
                XCTAssertNil(visit?.expandedID, view.id)
            } else {
                XCTAssertNil(visit, view.id)
            }
        }
    }

    func testDefaultQuestionVisitKeepsItsTerminalWhenTheEventPrecedesRemoval() async {
        let q = question("q", at: 2)
        await make([q])
        store.openFromList(q.id)

        await finishEvent(q)
        XCTAssertEqual(store.item(id: q.id), q)
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.noteVisit?.terminalIDs, [q.id])
        XCTAssertEqual(store.endedNotice(for: q.id)?.outcome, .answeredElsewhere)

        await snapshot([])
        XCTAssertEqual(store.noteVisit(for: q.id)?.lastReadable, q)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [q.id])
        XCTAssertEqual(store.displayItem(id: q.id), q)
        XCTAssertNil(store.receipt)
    }

    func testDefaultQuestionVisitWaitsForItsOwnTerminalAfterSnapshotRemoval() async {
        let q = question("q", at: 2), peer = note("other-session", at: 1, session: "codex:other")
        await make([q, peer])
        store.openFromList(q.id)
        await snapshot([])
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.noteVisit?.lastReadable, q)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        XCTAssertNil(store.endedNotice(for: q.id))

        await finishEvent(peer)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        XCTAssertNil(store.endedNotice(for: q.id))

        await finishEvent(q)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [q.id])
        XCTAssertEqual(store.endedNotice(for: q.id)?.outcome, .answeredElsewhere)
        XCTAssertEqual(store.endedNotice(for: q.id)?.by, "Another phone")
        XCTAssertNil(store.receipt)
    }

    func testOnlyAttributesTerminalsToNotesActuallyAdmittedToTheVisit() async {
        let old = note("old", at: 1), a = note("n", at: 2), original = question("q", at: 3)
        await make([original, a, old])
        await snapshot([original, a])
        store.openFromList(a.id)
        await finishEvent(old)
        XCTAssertEqual(store.noteVisit?.admittedIDs, [a.id, original.id])
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        XCTAssertNil(store.endedNotice(for: a.id))
    }

    func testOpenerDepartureKeepsHistoricalSlotAndBothTerminalOrdersWork() async {
        let bridge = note("bridge", at: 30, session: nil), after = note("after", at: 10, session: nil)
        let a = note("n1", at: 40), b = note("n2", at: 50)
        let original = question("q1", at: 20)
        await make([b, a, bridge, original, after])
        store.openFromList(original.id)
        XCTAssertNil(store.noteVisit?.expandedID)
        XCTAssertEqual(store.noteVisit?.anchor, original)
        await finishEvent(original)
        XCTAssertNotNil(store.item(id: original.id), "the snapshot still carries the request")
        XCTAssertEqual(store.noteVisit?.members, [a, b])
        XCTAssertNil(store.requestPages(store.state.inbox).rowByMemberID[original.id])
        XCTAssertEqual(store.noteVisit?.terminalIDs, [original.id])
        var stale = original
        stale.unread = true
        await snapshot([b, a, bridge, stale, after])
        XCTAssertEqual(store.noteVisit?.members, [a, b])
        await snapshot([b, a, bridge, after])
        check("open question leaves, notes keep historical slot", rows: [[a, b], [bridge], [after]],
              visit: original, members: [a, b], left: bridge, right: after)
        XCTAssertEqual(store.requestNavigation?.ids, [bridge, original, after].map(\.id))
        XCTAssertNil(store.endedNotice(for: original.id))
        await snapshot([a, bridge, after])
        XCTAssertFalse(store.noteVisit?.contains(b.id) == true)
        await finishEvent(b)
        XCTAssertEqual(store.noteVisit?.terminalIDs, [original.id, b.id])
        XCTAssertEqual(store.noteVisit?.members, [a])
        XCTAssertNil(store.endedNotice(for: original.id))
    }

    func testAnAdmittedQuestionLeavingDoesNotAdmitTheWaitingQuestion() async {
        let a = note("n", at: 1)
        let original = question("q1", at: 2), waiting = question("q2", at: 3)
        await make([original, a])
        store.openFromList(a.id)
        await snapshot([waiting, original, a])
        await snapshot([waiting, a])
        await finishEvent(original)
        check("admitted question leaves while the second waits", rows: [[waiting], [a]],
              visit: a, members: [a], left: nil, right: waiting)
        XCTAssertEqual(store.noteVisit?.reservedQuestionID, original.id)
        store.openFromList(waiting.id)
        check("waiting question folds when opened", rows: [[a, waiting]], visit: waiting,
              members: [a, waiting], left: nil, right: nil)
    }

    func testQuestionTransitionsPreserveTheDefaultSlotEvenWithConcurrentNoteArrivals() async {
        let a = note("n1", at: 1), b = note("n2", at: 2), c = note("n3", at: 3), d = note("n4", at: 4)
        let original = question("q", at: 5)
        await make([b, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.noteVisit?.expandedID, b.id)
        await snapshot([original, c, b, a])
        XCTAssertEqual(store.noteVisit?.expandedID, b.id)
        await snapshot([original, b, a])
        await snapshot([d, b, a])
        XCTAssertEqual(store.noteVisit?.expandedID, b.id)
        XCTAssertEqual(store.noteVisit?.notes, [a, b, d])
    }

    func testTemporaryOfflineRemovalIsReversibleAndDoesNotMakeATombstone() async throws {
        let a = note("n", at: 1), original = question("q", at: 2)
        await make([original, a])
        store.openFromList(a.id)
        let form = try XCTUnwrap(store.composer(for: original))
        form.toggle(question: 0, option: 0)
        await backend.setLink(.macOffline, for: mac)
        await backend.removeRequestForNow(macId: mac, requestId: original.requestId)
        await eventually { self.store.state.removedForNowIds.contains(original.id) }
        XCTAssertEqual(store.noteVisit?.members, [a])
        XCTAssertEqual(store.noteVisit?.terminalIDs, [])
        XCTAssertEqual(store.noteVisit?.reservedQuestionID, original.id)
        await backend.setLink(.online, for: mac)
        await eventually { self.store.noteVisit?.question?.id == original.id }
        XCTAssertTrue(store.composer(for: original) === form)
        XCTAssertTrue(form.isSelected(question: 0, option: 0))
        XCTAssertNil(store.endedNotice(for: a.id))
    }

    func testQuestionWithoutIdentityGetsASingletonVisitWhenItsFullViewArrives() async {
        let original = pageQuestion("q", at: 2, macId: mac, agentKey: nil)
        var summary = original
        summary.view = nil
        await make([summary])
        store.openNotification(macId: mac, rid: original.requestId, kind: "ask")
        XCTAssertNil(store.noteVisit)
        await snapshot([original])
        XCTAssertEqual(store.noteVisit?.members, [original])
        XCTAssertEqual(store.noteVisit?.question, original)
        XCTAssertNil(store.noteVisit?.key)
        XCTAssertNil(store.noteVisit?.expandedID)
        store.openNoteSlot(original.id)
        XCTAssertNil(store.noteVisit?.expandedID)
        var updated = original
        updated.unread = true
        await snapshot([updated])
        XCTAssertEqual(store.noteVisit?.members, [updated])
    }

    func testSummaryOnlyQuestionFoldsIntoTheOpenVisitWhenItsFullSessionArrives() async {
        let a = note("n", at: 1)
        let original = question("q", at: 2)
        var summary = original
        summary.view = nil
        await make([summary, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.noteVisit?.members, [a])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[summary.id]?.members, [summary])
        XCTAssertEqual(store.adjacentRequest(to: a.id, direction: -1), summary.id)
        await snapshot([original, a])
        XCTAssertEqual(store.noteVisit?.members, [a, original])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[original.id]?.members, [a, original])
        XCTAssertNil(store.adjacentRequest(to: a.id, direction: -1))
    }

    func testPlainNotesLeaveTheirWebSlotForAnOlderDrawableBody() async {
        var notes = (1...5).map { note("n\($0)", at: Int64($0)) }
        notes[4].view!.ask!.isMarkdown = false
        await make(notes)
        store.openFromList(notes[0].id)
        XCTAssertEqual(store.noteVisit?.webIDs, Set(notes.prefix(4).map(\.id)))
    }

    func testMixedGrantsFollowDrawableBodiesAndRetainTheDepartingRenderer() async {
        let notes = (1...4).map { note("n\($0)", at: Int64($0)) }
        var plain = note("plain", at: 10), empty = note("empty", at: 11), direct = question("q", at: 0)
        plain.view!.ask!.isMarkdown = false
        empty.view!.ask!.message.text = "  "
        direct.view!.ask!.message.text = ""
        direct.view!.ask!.questions[0].text = "Continue?"
        await make(notes)
        store.openFromList(notes[0].id)
        await snapshot(notes + [plain, empty, direct])
        XCTAssertEqual(store.noteVisit!.webIDs, Set(notes.map(\.id)))
        await snapshot([])
        XCTAssertEqual(store.noteVisit!.lastReadable.id, direct.id)
        XCTAssertFalse(store.noteVisit!.lastReadableHadWeb)

        await snapshot(notes + [plain, empty, direct])
        store.inboxPath = []
        store.openFromList(direct.id)
        XCTAssertEqual(store.noteVisit!.webIDs, Set(notes.suffix(3).map(\.id) + [direct.id]))
        await snapshot([])
        XCTAssertTrue(store.noteVisit!.lastReadableHadWeb)
        XCTAssertTrue(store.noteVisit!.webIDs.isEmpty)
    }

    func testASummaryOnlyQuestionIsNoGrantCandidate() async {
        let original = question("q", at: 1)
        await make([original])
        store.openFromList(original.id)
        XCTAssertEqual(store.noteVisit?.webIDs, [original.id])
        var summary = original
        summary.view = nil
        await snapshot([summary])
        XCTAssertNil(store.noteVisit, "A page whose opener has no full request is retired")
    }

    func testNotesThatNeverSharedAQuestionDrawTheirLastCardInWebAfterEveryoneLeft() async {
        let notes = (1...5).map { note("n\($0)", at: Int64($0)) }
        await make(Array(notes.prefix(4)))
        store.openFromList(notes[0].id)
        await snapshot(notes)
        XCTAssertFalse(store.noteVisit!.webIDs.contains(notes[4].id))
        await snapshot([])
        XCTAssertEqual(store.noteVisit!.lastReadable.id, notes[4].id)
        XCTAssertTrue(store.noteVisit!.lastReadableHadWeb)
    }

    func testQuestionArrivingAfterFourNotesKeepsOccupiedWebSlots() async {
        let notes = (1...4).map { note("n\($0)", at: Int64($0)) }
        let original = question("q", at: 5)
        await make(Array(notes.reversed()))
        store.openFromList(notes[0].id)
        await snapshot([original] + Array(notes.reversed()))
        XCTAssertEqual(store.noteVisit?.webIDs, Set(notes.map(\.id)))
        XCTAssertEqual(store.noteVisit?.expandedID, notes[3].id)
        store.inboxPath = []
        store.openFromList(original.id)
        XCTAssertEqual(store.noteVisit?.webIDs, Set(notes.dropFirst().map(\.id)).union([original.id]))
        XCTAssertNil(store.noteVisit?.expandedID)
        await finishEvent(original)
        XCTAssertEqual(store.noteVisit?.members, notes)
        XCTAssertEqual(store.noteVisit?.webIDs, Set(notes.map(\.id)))
    }

    func testMixedPagePlanAndReceiveAllKeepTheQuestionOutOfNoteActions() async throws {
        let a = note("n", at: 1), original = question("q", at: 3)
        await make([original, a])
        store.openFromList(a.id)
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        XCTAssertEqual(store.notePagePlan.steps.map(\.id), [a.id])
        XCTAssertFalse(store.canReceiveAll(row))
        let result = await store.receiveAll(row)
        XCTAssertEqual(result, .paused)
        let submissions = await backend.submissions
        XCTAssertTrue(submissions.isEmpty)

        let form = try XCTUnwrap(store.composer(for: a))
        form.setText("Keep the in-flight note's action", question: 0)
        var sending = a
        sending.state = .sending(clientMsgId: "pending", since: sending.receivedAt)
        sending.view?.ask?.replyMode = "interject"
        await snapshot([original, sending])
        XCTAssertTrue(store.notePagePlan.steps.isEmpty)
        XCTAssertEqual(store.notePagePlan.action, .interject)
    }

    func testAReceiveAllSwipeCapturedBeforeTheQuestionArrivesIsRejected() async throws {
        let a = note("n1", at: 1), b = note("n2", at: 2), original = question("q", at: 3)
        await make([b, a])
        let old = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        XCTAssertTrue(store.canReceiveAll(old))
        await snapshot([original, b, a])
        let current = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        XCTAssertEqual(current.id, old.id)
        XCTAssertEqual(current.question, original)
        let result = await store.receiveAll(old)
        XCTAssertEqual(result, .paused)
        let submissions = await backend.submissions
        XCTAssertTrue(submissions.isEmpty)
    }

    func testAReadingPositionSurvivesAnArrowRoundTripFromAPageOpenedAtAMemberThatIsNotItsAnchor() async {
        let left = note("left", at: 70, session: nil), right = note("right", at: 5, session: nil)
        let a = note("n1", at: 10), b = note("n2", at: 20), original = question("q1", at: 30)
        await make([left, original, b, a, right])
        // A push for the question opens the page at the question, while the row sits at its oldest note.
        store.openFromList(original.id)
        XCTAssertEqual(store.noteVisit?.id, original.id)
        XCTAssertEqual(store.noteVisit?.anchor, a)
        let position = RequestReadPosition(owner: original.id, anchor: original.id, distance: 9, fallback: 640)
        store.saveRequestReadPosition(position, for: original.id)

        store.switchRequest(from: original.id, direction: 1)
        XCTAssertEqual(store.inboxPath, [right.id])
        XCTAssertNil(store.requestReadPosition(for: right.id))
        store.switchRequest(from: right.id, direction: -1)
        XCTAssertEqual(store.inboxPath, [a.id], "the arrows return to the row, whichever member opened it")
        XCTAssertEqual(store.requestReadPosition(for: a.id), position)
    }

    func testAnEndedPageReservesNothingForRequestsThatArriveAfterIt() async {
        let a = note("n1", at: 1), original = question("q1", at: 2)
        await make([original, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.noteVisit?.reservedQuestionID, original.id)
        await snapshot([])
        await finishEvent(a)
        await finishEvent(original)
        XCTAssertNotNil(store.endedNotice(for: a.id))
        XCTAssertEqual(store.noteVisit?.members, [])

        let b = note("n2", at: 3), c = note("n3", at: 4), next = question("q2", at: 5)
        await snapshot([next, c, b])
        let pages = store.requestPages(store.state.inbox)
        XCTAssertEqual(pages.rowByMemberID[next.id]?.members, [b, c, next], "no card of the ended page is left to protect")
        XCTAssertEqual(pages.rows.count, 1)
    }

    func testAQuestionThatNeverSharedThePageDoesNotKeepItAliveAfterItsLastCardLeaves() async {
        let a = note("n", at: 1)
        let first = question("q1", at: 2), second = question("q2", at: 3)
        await make([second, first, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.noteVisit?.members, [a])
        XCTAssertNil(store.noteVisit?.reservedQuestionID)

        // The snapshot takes the note and one of the two questions; the other could now fold with a note.
        await snapshot([second])
        XCTAssertEqual(store.noteVisit?.members, [], "the visit never admitted the remaining question")
        await finishEvent(a)
        XCTAssertNotNil(store.endedNotice(for: a.id), "the same ending as when the finish event comes first")
    }
}

private extension MockBackend {
    func emitPageFinishForTest(_ item: InboxItem) -> String {
        // A second event is a barrier on this stream, independent of the inbox snapshot stream.
        let barrier = "test:" + UUID().uuidString
        eventOut.yield(.requestFinished(macId: item.macId, requestId: item.requestId, outcome: .answeredElsewhere, by: "Another phone"))
        eventOut.yield(.interjectConsumed(macId: item.macId, agentKey: barrier))
        return AgentItem.key(item.macId, barrier)
    }
}
