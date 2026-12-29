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
        backend = MockBackend(scenario: .notesPage, latency: 0)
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
            row.map { ($0.id, row.first!.id) }
        })
        XCTAssertEqual(inbox.rows.map { $0.members.map(\.id) }, expectedMembers, label, file: file, line: line)
        XCTAssertEqual(inbox.rowByMemberID.mapValues(\.id), expectedMap, label, file: file, line: line)
        XCTAssertEqual(sidebar.flatMap(\.rows), inbox.rows, label, file: file, line: line)
        XCTAssertEqual(store.inboxRowCount, expected.count, label, file: file, line: line)
        XCTAssertEqual(store.noteVisit?.id, opener.id, label, file: file, line: line)
        XCTAssertEqual(store.noteVisit?.members.map(\.id), members.map(\.id), label, file: file, line: line)
        let previous = store.adjacentRequest(to: opener.id, direction: -1)
        let next = store.adjacentRequest(to: opener.id, direction: 1)
        XCTAssertEqual(previous, left?.id, label, file: file, line: line)
        XCTAssertEqual(next, right?.id, label, file: file, line: line)
    }

    func testInboxCountIncludesReadAndFilteredRowsAcrossMacs() async {
        let a = note("a", at: 1), b = note("b", at: 2), q = question("q", at: 3)
        let late = note("late", at: 4)
        let office = MockData.officeMacId
        let other = groupNote("a", at: 1, macId: office)
        let otherQuestion = pageQuestion("q", at: 3, macId: office)
        await make([late, q, b, a, otherQuestion, other])
        XCTAssertEqual(store.unreadCount, 0)
        XCTAssertEqual(store.inboxRowCount, 3, "the mixed row, the later note and the other Mac")
        XCTAssertEqual(store.inboxRowCountsByMac, [mac: 2, office: 1])
        store.filter = .confirms
        XCTAssertTrue(store.inboxSections().isEmpty)
        XCTAssertEqual(store.inboxRowCount, 3)
        XCTAssertEqual(store.inboxRowCountsByMac.values.reduce(0, +), store.inboxRowCount)
        await snapshot([])
        XCTAssertEqual(store.inboxRowCount, 0)
        XCTAssertTrue(store.inboxRowCountsByMac.isEmpty)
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

    func testSecondQuestionLeavesAlreadySeparateLaterNotesAtTheirQueueSlot() async {
        let neighbor = note("neighbor", at: 35, session: nil)
        let a = note("n1", at: 40), b = note("n2", at: 50)
        let original = question("q1", at: 20), second = question("q2", at: 10)
        await make([b, a, neighbor, original])
        store.openFromList(neighbor.id)
        XCTAssertEqual(store.requestNavigation?.ids, [a, neighbor, original].map(\.id))
        await snapshot([b, a, neighbor, original, second])
        check("the earlier question already has a separate slot", rows: [[a, b], [neighbor], [original], [second]],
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
        let a = note("n1", at: 20), b = note("n2", at: 21)
        let original = question("q1", at: 50)
        await make([original, bridge, b, a, after])
        store.openFromList(original.id)
        XCTAssertNil(store.noteVisit?.expandedID)
        XCTAssertEqual(store.noteVisit?.anchor, a)
        await finishEvent(original)
        XCTAssertNotNil(store.item(id: original.id), "the snapshot still carries the request")
        XCTAssertEqual(store.noteVisit?.members, [a, b])
        XCTAssertNil(store.requestPages(store.state.inbox).rowByMemberID[original.id])
        XCTAssertEqual(store.noteVisit?.terminalIDs, [original.id])
        var stale = original
        stale.unread = true
        await snapshot([stale, bridge, b, a, after])
        XCTAssertEqual(store.noteVisit?.members, [a, b])
        await snapshot([bridge, b, a, after])
        check("open question leaves, notes keep historical slot", rows: [[bridge], [a, b], [after]],
              visit: original, members: [a, b], left: bridge, right: after)
        XCTAssertEqual(store.requestNavigation?.ids, [bridge, a, after].map(\.id))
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

    func testQuestionArrivalCollapsesUntouchedDefaultSlotOnSingleAndGroupedNotes() async throws {
        // Single untouched note -> question arrives: default slot collapses.
        let single = note("n0", at: 1)
        let q0 = question("q0", at: 2)
        await make([single])
        store.openFromList(single.id)
        XCTAssertEqual(store.noteVisit?.expandedID, single.id)
        await snapshot([q0, single])
        XCTAssertEqual(store.noteVisit?.members, [single, q0])
        XCTAssertNil(store.noteVisit?.expandedID)

        // Single note explicitly focused by user -> question arrives: stays expanded.
        let focused = note("nf", at: 10)
        let qf = question("qf", at: 11)
        await make([focused])
        store.openFromList(focused.id)
        store.noteReplyFocusChanged(focused.id, focused: true)
        await snapshot([qf, focused])
        XCTAssertEqual(store.noteVisit?.expandedID, focused.id)

        // Single note with only a saved passage annotation (empty reply box) -> question arrives: collapses.
        let annotated = note("na", at: 12)
        let qa = question("qa", at: 13)
        await make([annotated])
        store.openFromList(annotated.id)
        _ = try XCTUnwrap(store.composer(for: annotated)).addAnnotation(start: 0, end: 5, quote: "hello", note: "looks good")
        await snapshot([qa, annotated])
        XCTAssertNil(store.noteVisit?.expandedID)

        // Single note with an in-flight attachment preparation -> question arrives: stays expanded.
        let preparing = note("np", at: 14)
        let qp = question("qp", at: 15)
        await make([preparing])
        store.openFromList(preparing.id)
        let prepID = UUID()
        try XCTUnwrap(store.composer(for: preparing)).setAttachmentPreparation(prepID, active: true)
        await snapshot([qp, preparing])
        XCTAssertEqual(store.noteVisit?.expandedID, preparing.id)

        // Grouped notes with untouched default slot -> question arrives: collapses even with concurrent note arrivals.
        let a = note("n1", at: 21), b = note("n2", at: 22), c = note("n3", at: 23), d = note("n4", at: 24)
        let original = question("q", at: 25)
        await make([b, a])
        store.openFromList(a.id)
        XCTAssertEqual(store.noteVisit?.expandedID, b.id)
        await snapshot([original, c, b, a])
        XCTAssertNil(store.noteVisit?.expandedID)
        await snapshot([original, b, a])
        await snapshot([d, b, a])
        XCTAssertNil(store.noteVisit?.expandedID)
        XCTAssertEqual(store.noteVisit?.notes, [a, b])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[d.id]?.members, [d])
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
        XCTAssertEqual(store.inboxRowCount, 2)
        XCTAssertEqual(store.noteVisit?.members, [a])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[summary.id]?.members, [summary])
        XCTAssertEqual(store.adjacentRequest(to: a.id, direction: -1), summary.id)
        await snapshot([original, a])
        XCTAssertEqual(store.inboxRowCount, 1)
        XCTAssertEqual(store.noteVisit?.members, [a, original])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[original.id]?.members, [a, original])
        XCTAssertNil(store.adjacentRequest(to: a.id, direction: -1))
    }

    func testTheFooterAndTheCapturedBatchUseTheOrderingOfTheWholeSession() async throws {
        var first = note("first", at: 3), second = note("second", at: 1), q = question("q", at: 5)
        first.view!.sequence = 1
        second.view!.sequence = 2
        q.view!.sequence = 3
        for sequence: UInt64? in [4, nil] {
            var late = note("late", at: 6)
            late.view!.sequence = sequence
            await make([late, q, second, first])
            store.openFromList(q.id)
            store.markVisitNotesSeen([first.id, second.id])
            let visit = try XCTUnwrap(store.noteVisit)
            let ids = sequence == nil ? [second.id, first.id] : [first.id, second.id]
            XCTAssertEqual(store.notePagePlan.steps.map(\.id), ids)
            XCTAssertEqual(store.captureRequestPage(visit).ids, ids + [q.id])
            XCTAssertEqual(store.captureRequestPage(visit, intent: .cancel).ids, ids + [q.id])
        }
    }

    func testMemberAddressedOpensAndArrowPositionsBelongToTheTwoProjectedRows() async throws {
        let a = note("n1", at: 1), b = note("n2", at: 2), q = question("q", at: 3)
        let c = note("n3", at: 4), d = note("n4", at: 5)
        await make([d, c, q, b, a])
        for filter: InboxFilter in [.all, .asks, .mac(mac)] {
            let rows = store.inboxSections(filter: filter).flatMap { store.requestPages($0.items).rows }
            XCTAssertEqual(rows.map(\.id), [c.id, a.id])
            XCTAssertEqual(rows.map(\.displayed), [d, q])
        }
        store.openNotification(macId: mac, rid: b.requestId, kind: "ask")
        XCTAssertEqual(store.noteVisit?.members, [a, b, q])
        XCTAssertNil(store.requestReadPosition(for: b.id), "A first open starts at the page top, even for N2")
        let prefix = RequestReadPosition(owner: b.id, anchor: b.id, distance: 7, fallback: 119)
        let suffix = RequestReadPosition(owner: d.id, anchor: d.id, distance: -8, fallback: 236)
        store.saveRequestReadPosition(prefix, for: b.id)
        store.open(macId: mac, requestId: q.requestId)
        XCTAssertEqual(store.inboxPath, [b.id])
        XCTAssertEqual(store.requestReadPosition(for: b.id), prefix)
        store.switchRequest(from: b.id, direction: -1)
        XCTAssertEqual(store.noteVisit?.members, [c, d])
        XCTAssertNil(store.requestReadPosition(for: c.id))
        store.saveRequestReadPosition(suffix, for: c.id)
        store.switchRequest(from: c.id, direction: 1)
        XCTAssertEqual(store.requestReadPosition(for: a.id), prefix)
        store.switchRequest(from: a.id, direction: -1)
        XCTAssertEqual(store.requestReadPosition(for: c.id), suffix)
        store.openNotification(macId: mac, rid: d.requestId, kind: "ask")
        XCTAssertEqual(store.inboxPath, [c.id])
    }

    func testDelayedSplitFollowsOnlyTheFocusedNoteReply() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        for blur in [false, true] {
            await make([prefix, summary, suffix])
            store.openFromList(prefix.id)
            let reply = try XCTUnwrap(store.composer(for: suffix))
            reply.setText("Unsent reply", question: 0)
            store.noteReplyFocusChanged(prefix.id, focused: true)
            store.noteReplyFocusChanged(suffix.id, focused: true)
            store.noteReplyFocusChanged(prefix.id, focused: false)
            let saved = store.drafts.draft(key: suffix.id)
            let unread = store.item(id: suffix.id)?.unread
            if blur { store.noteReplyFocusChanged(suffix.id, focused: false) }
            XCTAssertEqual(store.noteVisit?.expandedID, suffix.id)
            XCTAssertTrue(store.noteVisit!.chosen)
            XCTAssertEqual(store.drafts.draft(key: suffix.id), saved)
            XCTAssertEqual(store.item(id: suffix.id)?.unread, unread)
            await snapshot([prefix, q, suffix])
            XCTAssertEqual(store.noteVisit?.members, blur ? [prefix, q] : [suffix])
            XCTAssertEqual(store.item(id: suffix.id)?.unread, unread)
            XCTAssertEqual(store.drafts.draft(key: suffix.id), saved)
            XCTAssertTrue(store.composer(for: suffix) === reply)
            XCTAssertEqual(reply.answers[0].text, "Unsent reply")
            if !blur {
                await finishEvent(suffix)
                XCTAssertNil(store.noteVisit?.focusedReplyID)
            }
        }
    }

    func testStaleRemovalAndReceiptSwipesCannotCrossAHydratedBoundary() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        await make([prefix, suffix, summary])
        store.openFromList(suffix.id)
        let old = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[prefix.id])
        await snapshot([prefix, suffix, q])
        XCTAssertEqual(store.noteVisit?.members, [prefix, q])
        let received = await store.receiveAll(old)
        XCTAssertEqual(received, .paused)
        await backend.setLink(.macOffline, for: mac)
        await eventually { self.store.canRemoveForNow(prefix) }
        await store.removeForNow(old)
        XCTAssertTrue(store.state.removedForNowIds.isEmpty)
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[suffix.id])
        await store.removeForNow(row)
        await eventually { self.store.state.removedForNowIds == [suffix.id] }
        XCTAssertEqual(store.noteVisit?.members, [prefix, q])
        XCTAssertEqual(store.inboxPath, [suffix.id], "The historical opener now belongs to the removed sibling")
    }

    func testClosingTheEndedPrefixLeavesTheReassignedOpenersDraftAndFutureVisitAlone() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        await make([prefix, suffix, summary])
        store.openFromList(suffix.id)
        let form = try XCTUnwrap(store.composer(for: suffix))
        form.setText("Saved on the sibling", question: 0)
        form.flush()
        await snapshot([prefix, suffix, q])
        for member in [prefix, q] { await finishEvent(member) }
        await snapshot([suffix])
        let saved = store.drafts.draft(key: suffix.id)
        XCTAssertNotNil(store.endedNotice(for: suffix.id))
        store.inboxPath = []
        XCTAssertEqual(store.drafts.draft(key: suffix.id), saved, "Closing the prefix must not resave the sibling's draft")
        store.openFromList(suffix.id)
        XCTAssertNil(store.endedNotice(for: suffix.id), "This is the still-pending sibling, not the ended visit")
        let next = question("q2", at: 4)
        await snapshot([next, suffix])
        XCTAssertEqual(store.noteVisit?.members, [suffix, next])
        XCTAssertTrue(store.composer(for: suffix) === form)
        XCTAssertEqual(form.answers[0].text, "Saved on the sibling")
    }

    func testEndedPrefixDoesNotDisableTheOfflineSiblingAtTheOriginalOpener() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        await make([prefix, suffix, summary])
        store.openFromList(suffix.id)
        await snapshot([prefix, suffix, q])
        for member in [prefix, q] { await finishEvent(member) }
        await snapshot([suffix])
        XCTAssertTrue(store.noteVisit!.isEmpty)
        XCTAssertNotNil(store.endedNotice(for: suffix.id))
        await backend.setLink(.macOffline, for: mac)
        await eventually { self.store.state.requestConnection(macId: self.mac) == .macOffline }
        XCTAssertTrue(store.canRemoveForNow(suffix))
        let side = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[suffix.id])
        await store.removeForNow(side)
        await eventually { self.store.state.removedForNowIds == [suffix.id] }
        XCTAssertEqual(store.inboxPath, [suffix.id], "The remote ending still belongs to the prefix detail")
    }

    func testHydratingAQuestionSplitsTheAliasedNotesAtTheActiveWriter() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        for focused in [false, true] {
            await make([suffix, summary, prefix])
            store.openFromList(prefix.id)
            store.openNoteSlot(suffix.id)
            let form = try XCTUnwrap(store.composer(for: suffix))
            form.setText("Reply on n3", question: 0)
            store.bindProjectPicker(for: prefix.id)
            let writer = try XCTUnwrap(store.projectPicker(for: prefix.id))
            await writer.load()
            writer.beginAdd()
            writer.addText = "Project draft on n3"
            writer.addFocusChanged(focused)
            let owner = focused ? suffix.id : prefix.id
            let passage = RequestReadPosition(owner: owner, anchor: owner, distance: 12, fallback: 280)
            store.saveRequestReadPosition(passage, for: prefix.id)
            XCTAssertEqual(store.requestNavigation?.slot(of: suffix.id), store.requestNavigation?.slot(of: prefix.id))

            await snapshot([suffix, q, prefix])
            let visit = try XCTUnwrap(store.noteVisit)
            XCTAssertEqual(visit.id, prefix.id)
            XCTAssertEqual(store.requestReadPosition(for: visit.id), passage)
            XCTAssertEqual(visit.members, focused ? [suffix] : [prefix, q])
            XCTAssertEqual(visit.admittedIDs, Set(visit.members.map(\.id)))
            XCTAssertEqual(visit.expandedID, focused ? suffix.id : nil)
            XCTAssertNotEqual(store.requestNavigation?.slot(of: suffix.id), store.requestNavigation?.slot(of: prefix.id))
            let other = focused ? prefix.id : suffix.id
            XCTAssertTrue([-1, 1].contains { store.adjacentRequest(to: visit.id, direction: $0) == other })
            store.bindProjectPicker(for: visit.id)
            XCTAssertEqual(store.projectDrafts(for: visit).map(\.owner), focused ? [suffix.id] : [])
            XCTAssertEqual(store.discardSummary(for: store.captureRequestPage(visit, intent: .cancel)).counts[.addTodoDraft],
                           focused ? 1 : nil)
            XCTAssertEqual(writer.addText, "Project draft on n3")
            XCTAssertEqual(writer.addFocused, focused)
            XCTAssertTrue(store.composer(for: suffix) === form)
            XCTAssertEqual(form.answers[0].text, "Reply on n3")

            // A further snapshot cannot pull the old opener back into the editor's page.
            await snapshot([prefix, suffix, q])
            XCTAssertEqual(store.noteVisit?.members, visit.members)
        }
    }

    func testTheRetiredNotesOpenerKeepsItsQueueSlotWhenTheQuestionHydrates() async {
        let opener = note("opener", at: 0), n1 = note("n1", at: 1), q = question("q", at: 2), n3 = note("n3", at: 3)
        var summary = q
        summary.view = nil
        await make([n3, summary, n1, opener])
        store.openFromList(opener.id)
        await finishEvent(opener)
        await snapshot([n3, summary, n1])
        await snapshot([n3, q, n1])
        XCTAssertEqual(store.noteVisit?.id, opener.id)
        XCTAssertEqual(store.noteVisit?.members, [n1, q])
        XCTAssertEqual(store.requestNavigation?.slot(of: n1.id), opener.id)
        XCTAssertEqual(store.requestNavigation?.slot(of: n3.id), n3.id)
        XCTAssertTrue([-1, 1].contains { store.adjacentRequest(to: opener.id, direction: $0) == n3.id })
    }

    func testAnUnfocusedNonAnchorOpenerKeepsThePrefixAndItsOldRequestStillOpensTheSuffix() async throws {
        let first = note("n1", at: 1), q = question("q", at: 2), last = note("n3", at: 3)
        var summary = q
        summary.view = nil
        for entrance in ["arrow", "sidebar", "notification"] {
            await make([last, summary, first])
            store.openFromList(last.id)
            store.openNoteSlot(last.id)
            let reply = try XCTUnwrap(store.composer(for: last))
            reply.setText("Saved but not focused", question: 0)
            let originalEpoch = store.requestNavigationEpoch
            await snapshot([last, q, first])
            XCTAssertEqual(store.noteVisit?.members, [first, q])
            XCTAssertEqual(store.noteVisit?.id, last.id)
            XCTAssertEqual(store.requestNavigationEpoch, originalEpoch)
            if entrance == "sidebar" {
                store.openFromList(last.id)
            } else if entrance == "notification" {
                store.open(macId: mac, requestId: last.requestId)
            } else {
                let direction = try XCTUnwrap([-1, 1].first { store.adjacentRequest(to: last.id, direction: $0) == last.id })
                store.switchRequest(from: last.id, direction: direction)
            }
            XCTAssertEqual(store.noteVisit?.members, [last], entrance)
            XCTAssertEqual(store.requestNavigationEpoch, originalEpoch + 1, entrance)
            XCTAssertTrue(store.composer(for: last) === reply, entrance)
            XCTAssertEqual(reply.answers[0].text, "Saved but not focused")
        }
    }

    func testReassignedLiveOpenerCannotFinishTheEditorsVisitInEitherEventOrder() async throws {
        let prefix = note("n1", at: 1), q = question("q", at: 2), suffix = note("n3", at: 3)
        var summary = q
        summary.view = nil
        for eventFirst in [true, false] {
            await make([summary, prefix, suffix])
            store.openFromList(prefix.id)
            store.bindProjectPicker(for: prefix.id)
            let writer = try XCTUnwrap(store.projectPicker(for: prefix.id))
            writer.beginAdd()
            writer.addFocusChanged(true)
            await snapshot([q, prefix, suffix])
            XCTAssertFalse(store.noteVisit!.contains(prefix.id))
            if eventFirst { await finishEvent(prefix) }
            await snapshot([q, suffix])
            if !eventFirst { await finishEvent(prefix) }
            XCTAssertEqual(store.noteVisit?.terminalIDs, [])
            XCTAssertEqual(store.noteVisit?.admittedIDs, [suffix.id])
            XCTAssertEqual(store.noteVisit?.members, [suffix])
            XCTAssertNil(store.endedNotice(for: prefix.id))
        }
    }

    func testRefetchingTheLastOldViewMovesTheFocusedReplyWithoutKeepingItsFormerQuestion() throws {
        let cached = note("n3", at: 2)
        var first = note("n1", at: 1), q = question("q", at: 3)
        first.view!.sequence = 0
        q.view!.sequence = 1
        var full = cached
        full.view!.sequence = 2
        let initial = projectRequestPages([q, cached, first]) { _ in false }
        for editing in [nil, cached.id] {
            var visit = NoteVisit(opener: q, row: try XCTUnwrap(initial.rowByMemberID[q.id]))
            visit.open(cached.id)
            let hydrated = projectRequestPages([q, full, first], openVisit: visit) { _ in false }
            visit.reconcile(projection: hydrated, editing: editing) { _ in true }
            XCTAssertEqual(visit.members, editing == nil ? [first, q] : [full])
            XCTAssertEqual(visit.questionID, editing == nil ? q.id : nil)
            XCTAssertEqual(visit.reservedQuestionID, editing == nil ? q.id : nil)
            XCTAssertEqual(visit.expandedID, editing)
        }
    }

    func testWaitingQuestionAbsorbsUnreservedNotesWhenTheHeldQuestionEnds() async {
        let n1 = note("n1", at: 1), n2 = note("n2", at: 2), q = question("q", at: 3)
        let n3 = note("n3", at: 4), n4 = note("n4", at: 5), q2 = question("q2", at: 6)
        let unseen = note("hydrated", at: 0)
        for eventFirst in [true, false] {
            await make([n1, n2, q])
            store.openFromList(n2.id)
            await snapshot([n1, n2, q, n3])
            XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[n1, n2, q], [n3]])
            await snapshot([unseen, n1, n2, q, n3, n4, q2])
            XCTAssertEqual(store.noteVisit?.members, [n1, n2, q])
            XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[unseen, n3, n4], [n1, n2, q], [q2]])
            if eventFirst { await finishEvent(q) }
            await snapshot([unseen, n1, n2, n3, n4, q2])
            if !eventFirst { await finishEvent(q) }
            XCTAssertEqual(store.noteVisit?.members, [n1, n2])
            XCTAssertEqual(store.noteVisit?.terminalIDs, [q.id])
            XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[unseen, n3, n4, q2], [n1, n2]])
            store.inboxPath = []
            XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[unseen, n1, n2, n3, n4, q2]])
            store.openFromList(n3.id)
            XCTAssertEqual(store.noteVisit?.question?.id, q2.id)
        }
    }

    func testQuestionArrivingAfterTheHeldQuestionEndsAbsorbsOnlyUnreservedOlderNotes() async {
        let n1 = note("n1", at: 1), q1 = question("q1", at: 2), n3 = note("n3", at: 3)
        let q2 = question("q2", at: 4), newer = note("newer", at: 5)
        await make([q1, n1])
        store.openFromList(n1.id)
        await snapshot([n3, q1, n1])
        await snapshot([n3, n1])
        await finishEvent(q1)
        XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[n3], [n1]])

        await snapshot([newer, q2, n3, n1])
        check("new question uses the unreserved older notes", rows: [[newer], [n3, q2], [n1]],
              visit: n1, members: [n1], left: nil, right: n3)

        store.inboxPath = []
        XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[newer], [n1, n3, q2]])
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
        var plain = note("plain", at: 10), empty = note("empty", at: 11), direct = question("q", at: 12)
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
        XCTAssertNil(store.noteVisit?.expandedID)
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
