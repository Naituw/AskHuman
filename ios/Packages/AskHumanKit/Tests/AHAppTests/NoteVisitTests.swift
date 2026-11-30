import XCTest
import AHCore

final class NoteVisitTests: XCTestCase {
    private let empty: (String) -> Bool = { _ in false }

    func testVisitStartsWithItsOpenerAlone() {
        let opener = groupNote("opener", at: 1)
        let visit = NoteVisit(opener: opener)
        XCTAssertEqual(visit.id, opener.id)
        XCTAssertEqual(visit.key, NoteGroupKey(opener))
        XCTAssertEqual(visit.members, [opener])
        XCTAssertEqual(visit.webIDs, [opener.id])
        XCTAssertEqual(visit.lastReadable, opener)
        XCTAssertEqual(visit.expandedID, opener.id)
        XCTAssertFalse(visit.chosen)
        XCTAssertTrue(visit.terminalIDs.isEmpty)
        XCTAssertTrue(visit.isLast)
        XCTAssertFalse(visit.isGroup)
        XCTAssertFalse(visit.isEmpty)
    }

    func testWebSlotsStayWithLiveCardsAndOnlyVacanciesGoToNewerCards() {
        let notes = (1...7).map { groupNote(String($0), at: Int64($0)) }
        var visit = NoteVisit(opener: notes[0], inbox: Array(notes.prefix(6)))
        XCTAssertEqual(visit.webIDs, Set(notes[2...5].map(\.id)))
        visit.reconcile(inbox: notes, removedForNow: [], filled: empty)
        XCTAssertEqual(visit.webIDs, Set(notes[2...5].map(\.id)))
        visit.markFinished(notes[2].id)
        XCTAssertEqual(visit.webIDs, Set(notes[3...6].map(\.id)))
        visit.reconcile(inbox: [notes[0]], removedForNow: [], filled: empty)
        XCTAssertEqual(visit.webIDs, [notes[0].id])
        visit.markFinished(notes[0].id)
        XCTAssertTrue(visit.webIDs.isEmpty)
    }

    func testAPageOpenedOnAnOlderNoteGathersItsSessionAndOpensTheNewestSlot() {
        let first = groupNote("first", at: 1), middle = groupNote("middle", at: 2), last = groupNote("last", at: 3)
        let visit = NoteVisit(
            opener: first, inbox: [last, groupNote("other", macId: "office"), groupNote("elsewhere", projectKey: "x"), middle, first]
        )
        XCTAssertEqual(visit.id, first.id)
        XCTAssertEqual(visit.members, [first, middle, last])
        XCTAssertEqual(visit.anchor, first)
        XCTAssertEqual(visit.newest, last)
        XCTAssertEqual(visit.lastReadable, last)
        XCTAssertEqual(visit.expandedID, last.id)
        XCTAssertFalse(visit.chosen)
        XCTAssertTrue(visit.isGroup)
        XCTAssertFalse(visit.isLast)
    }

    func testGroupingDisabledKeepsBothExistingAndNewSessionNotesOffThePage() {
        let opener = groupNote("opener", at: 1), second = groupNote("second", at: 2), third = groupNote("third", at: 3)
        var visit = NoteVisit(opener: opener, inbox: [second, opener], grouped: false)
        XCTAssertNil(visit.key)
        XCTAssertEqual(visit.members, [opener])
        let delta = visit.reconcile(inbox: [third, second, opener], removedForNow: [], filled: empty)
        XCTAssertTrue(delta.entered.isEmpty)
        XCTAssertEqual(visit.members, [opener])
        XCTAssertEqual(visit.expandedID, opener.id)
    }

    func testAnUngroupableOpenerNeverGathersOthers() {
        let opener = groupNote("opener", agentKey: nil)
        var visit = NoteVisit(opener: opener, inbox: [groupNote("also-missing", agentKey: nil), groupNote("other"), opener])
        XCTAssertNil(visit.key)
        XCTAssertEqual(visit.members, [opener])
        visit.reconcile(inbox: [groupNote("also-missing", agentKey: nil), groupNote("other"), opener], removedForNow: [], filled: empty)
        XCTAssertEqual(visit.members, [opener])
        var summary = opener
        summary.view = nil
        visit.reconcile(inbox: [summary], removedForNow: [], filled: empty)
        XCTAssertEqual(visit.members, [summary])
        XCTAssertEqual(visit.lastReadable, opener, "a card that is only a summary again is not what the page keeps showing")
    }

    func testTheDefaultSlotFollowsANewcomerOnlyWhileItIsEmptyAndNobodyChose() {
        let opener = groupNote("opener", at: 1), second = groupNote("second", at: 2), third = groupNote("third", at: 3)
        var visit = NoteVisit(opener: opener)
        var delta = visit.reconcile(inbox: [second, opener], removedForNow: [], filled: empty)
        XCTAssertEqual(delta.entered, [second.id])
        XCTAssertEqual(visit.expandedID, second.id, "nothing was chosen and the open slot held nothing")

        delta = visit.reconcile(inbox: [third, second, opener], removedForNow: [], filled: { $0 == second.id })
        XCTAssertEqual(delta.entered, [third.id])
        XCTAssertEqual(visit.expandedID, second.id, "a slot that holds a reply stays the open one")

        visit.collapse()
        visit.reconcile(inbox: [groupNote("fourth", at: 4), third, second, opener], removedForNow: [], filled: empty)
        XCTAssertNil(visit.expandedID, "a slot that was closed does not reopen by itself")
    }

    func testAChosenSlotNeverMovesWhenCardsArrive() {
        let opener = groupNote("opener", at: 1), second = groupNote("second", at: 2)
        var visit = NoteVisit(opener: opener)
        visit.open(opener.id)
        XCTAssertTrue(visit.chosen)
        visit.reconcile(inbox: [second, opener], removedForNow: [], filled: empty)
        XCTAssertEqual(visit.expandedID, opener.id)
        visit.open(second.id)
        XCTAssertEqual(visit.expandedID, second.id)
        visit.open("unknown")
        XCTAssertEqual(visit.expandedID, second.id, "only a card of the page has a slot")
    }

    func testReconciliationReportsBothDeltasOldestFirstIncludingTimestampTies() {
        let a = groupNote("a", at: 1), b = groupNote("b", at: 2), c = groupNote("c", at: 2)
        let d = groupNote("d", at: 3), e = groupNote("e", at: 4)
        var visit = NoteVisit(opener: a)
        XCTAssertEqual(visit.reconcile(inbox: [c, b, a], removedForNow: [], filled: empty).entered, [b.id, c.id])
        visit.open(c.id)
        let delta = visit.reconcile(inbox: [e, d, c], removedForNow: [], filled: empty)
        XCTAssertEqual(delta.entered, [d.id, e.id])
        XCTAssertEqual(delta.departed, [a.id, b.id])
        XCTAssertEqual(visit.expandedID, c.id)
        XCTAssertTrue(visit.contains(a.id), "the opener still names this visit")
        XCTAssertFalse(visit.contains(b.id), "snapshot disappearance alone is not a finish")
    }

    func testMiddleAndOpeningCardCanFinishWithoutChangingTheVisitID() {
        let first = groupNote("first", at: 1), middle = groupNote("middle", at: 2), last = groupNote("last", at: 3)
        var visit = NoteVisit(opener: first, inbox: [last, middle, first])
        visit.open(first.id)
        XCTAssertEqual(visit.markFinished(middle.id).departed, [middle.id])
        XCTAssertEqual(visit.members, [first, last])
        XCTAssertEqual(visit.expandedID, first.id)
        let delta = visit.markFinished(first.id)
        XCTAssertEqual(delta.departed, [first.id])
        XCTAssertTrue(delta.entered.isEmpty)
        XCTAssertEqual(visit.id, first.id)
        XCTAssertEqual(visit.members, [last])
        XCTAssertNil(visit.expandedID, "the slot left with its card; no other card takes it over")
        XCTAssertEqual(visit.anchor, last)
        XCTAssertTrue(visit.isLast)
        XCTAssertTrue(visit.contains(middle.id))
        XCTAssertEqual(visit.terminalIDs, [first.id, middle.id])
    }

    func testSnapshotRefreshesSendingAndFailedMembersInPlace() {
        var a = groupNote("a"), b = groupNote("b")
        var visit = NoteVisit(opener: a)
        visit.reconcile(inbox: [b, a], removedForNow: [], filled: empty)
        a.state = .sending(clientMsgId: "one", since: a.receivedAt)
        b.state = .failed(clientMsgId: "two", reason: "unavailable")
        b.unread = true
        b.view?.ask?.replyMode = "off"
        let delta = visit.reconcile(inbox: [b, a], removedForNow: [], filled: empty)
        XCTAssertTrue(delta.entered.isEmpty)
        XCTAssertTrue(delta.departed.isEmpty)
        XCTAssertEqual(visit.members, [a, b])
        XCTAssertEqual(visit.lastReadable, b)
    }

    func testAStaleSnapshotCannotResurrectAFinishedCard() {
        let opener = groupNote("opener", at: 1), later = groupNote("later", at: 2)
        var visit = NoteVisit(opener: opener, inbox: [later, opener])
        visit.markFinished(later.id)
        XCTAssertTrue(visit.markFinished(later.id).departed.isEmpty)
        let delta = visit.reconcile(inbox: [later, opener], removedForNow: [], filled: empty)
        XCTAssertTrue(delta.entered.isEmpty)
        XCTAssertTrue(delta.departed.isEmpty)
        XCTAssertTrue(visit.contains(later.id))
        XCTAssertEqual(visit.members, [opener])
    }

    func testTemporarilyRemovedMemberCanReturn() {
        let opener = groupNote("opener", at: 1), later = groupNote("later", at: 2)
        var visit = NoteVisit(opener: opener, inbox: [later, opener])
        let inbox = [later, opener]
        visit.open(later.id)
        XCTAssertEqual(visit.reconcile(inbox: inbox, removedForNow: [later.id], filled: empty).departed, [later.id])
        XCTAssertNil(visit.expandedID)
        XCTAssertFalse(visit.contains(later.id))
        XCTAssertTrue(visit.terminalIDs.isEmpty)
        XCTAssertEqual(visit.reconcile(inbox: inbox, removedForNow: [], filled: empty).entered, [later.id])
        XCTAssertNil(visit.expandedID, "a card that comes back does not take a slot")
    }

    func testTheFinalDepartureKeepsTheLastReadableBodyAcrossSnapshotsAndFinishEvents() {
        let first = groupNote("first", at: 1), last = groupNote("last", at: 2)
        var visit = NoteVisit(opener: first, inbox: [last, first])
        visit.markFinished(first.id)
        XCTAssertEqual(visit.reconcile(inbox: [], removedForNow: [], filled: empty).departed, [last.id])
        XCTAssertTrue(visit.markFinished(last.id).departed.isEmpty)
        visit.reconcile(inbox: [last, first], removedForNow: [], filled: empty)
        XCTAssertTrue(visit.isEmpty)
        XCTAssertFalse(visit.isLast)
        XCTAssertNil(visit.newest)
        XCTAssertNil(visit.anchor)
        XCTAssertNil(visit.expandedID)
        XCTAssertEqual(visit.lastReadable, last)
        XCTAssertEqual(visit.id, first.id)
    }
}
