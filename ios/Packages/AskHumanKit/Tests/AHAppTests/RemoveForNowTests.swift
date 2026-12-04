import XCTest
import AHProtocol
import AHStore
@testable import AHMock
@testable import AHCore

/// "Remove for now" as the screens see it (docs/specs/ios-offline-remove.md): when it is offered, what it does to the lists, the
/// page and the draft, and what brings the request back.
@MainActor
final class RemoveForNowTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!
    private var drafts: MemoryDraftStore!

    private func make() async {
        backend = MockBackend(scenario: .demo, latency: 0)
        drafts = MemoryDraftStore()
        store = AppStore(backend: backend, drafts: drafts, defaults: UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!)
        store.advanceTiming = .immediate
        await store.start()
        await eventually("first state") { self.store.state.foreground && self.store.pendingCount == 5 }
    }

    private func item(_ requestId: String) throws -> InboxItem {
        try XCTUnwrap(store.state.inbox.first { $0.requestId == requestId })
    }

    private func row(_ id: String) throws -> RequestPageRow {
        try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[id])
    }

    private func link(_ link: MacLink, of macId: String = MockData.homeMacId) async {
        await backend.setLink(link, for: macId)
        await eventually("the link shows") { self.store.state.macs.first { $0.id == macId }?.link == link }
    }

    private func pendingCount(of macId: String) -> Int? { store.state.macs.first { $0.id == macId }?.pendingCount }

    func testRemovingAnOfflineVisitAfterItsOpenerLeavesKeepsEveryLiveDraft() async throws {
        await make()
        let mac = MockData.homeMacId
        let a = groupNote("a", at: 1, macId: mac), b = groupNote("b", at: 2, macId: mac), c = groupNote("c", at: 3, macId: mac)
        let other = try item("req-migration")
        await backend.replaceInboxForTest([c, b, a, other])
        await eventually { self.store.pendingCount == 4 }
        store.openFromList(a.id)
        for card in [b, c] { try XCTUnwrap(store.composer(for: card)).setText(card.requestId, question: 0) }
        await link(.macOffline)
        store.removalPrompt = a.id
        await backend.simulateFinishedElsewhere(requestId: a.requestId, macId: mac)
        await eventually { self.store.item(id: a.id) == nil && self.store.noteVisit?.members.count == 2 }
        XCTAssertEqual(store.removalPrompt, a.id)
        await store.removeForNow(try row(b.id))
        await eventually { self.store.state.inbox == [other] }
        XCTAssertTrue(store.inboxPath.isEmpty)
        XCTAssertNil(store.removalPrompt)
        XCTAssertEqual(store.state.removedForNowIds, [b.id, c.id])
        for card in [b, c] { XCTAssertEqual(drafts.draft(key: card.id)?.answers.first?.text, card.requestId) }
        await link(.online)
        await eventually { self.store.pendingCount == 3 }
        let restored = store.requestPages(store.state.inbox).rowByMemberID[b.id]
        XCTAssertEqual(restored?.members.map(\.id), [b.id, c.id])
        XCTAssertEqual(restored?.hasDraft, true)
    }

    func testSidebarRemovalUsesTheVisibleMembersAndKeepsAnUnrelatedDetailOpen() async throws {
        await make()
        let mac = MockData.homeMacId
        let a = groupNote("a", at: 1, macId: mac), b = groupNote("b", at: 2, macId: mac)
        var later = groupNote("c", at: 3, macId: mac)
        let other = try item("req-migration")
        later.view!.agentKey = "codex:another-session"
        await backend.replaceInboxForTest([a, b, later, other])
        await eventually { self.store.item(id: later.id) != nil }
        store.openFromList(other.id)
        await link(.macOffline)
        await store.removeForNow(try row(a.id))
        await eventually { self.store.state.removedForNowIds == [a.id, b.id] }
        XCTAssertEqual(store.inboxPath, [other.id])
        XCTAssertNotNil(store.item(id: later.id))
    }

    func testItIsOfferedOnlyWhileTheMacIsOffline() async throws {
        await make()
        let request = try item("req-migration")
        let expected: [(MacLink, Bool)] = [(.online, false), (.connecting, false), (.brokerDown, false), (.macOffline, true)]
        for (state, offered) in expected {
            await link(state)
            XCTAssertEqual(store.canRemoveForNow(request), offered, "\(state)")
        }
        XCTAssertFalse(store.canRemoveForNow(try item("req-select")), "the other Mac is online")
        await link(.online)
        XCTAssertFalse(store.canRemoveForNow(request))
    }

    func testRemovingTakesTheRequestOffTheListsAndTheOpenPageGivesWayToTheList() async throws {
        await make()
        let request = try item("req-migration")
        XCTAssertEqual(pendingCount(of: MockData.homeMacId), 3)
        store.openFromList(request.id)
        XCTAssertEqual(store.inboxPath, [request.id])
        await link(.macOffline)

        await store.removeForNow(try row(request.id))
        await eventually("off the list") { !self.store.state.inbox.contains { $0.id == request.id } }

        XCTAssertEqual(store.pendingCount, 4)
        XCTAssertEqual(pendingCount(of: MockData.homeMacId), 2, "the count of its Mac is down")
        XCTAssertTrue(store.inboxPath.isEmpty, "back at the list, not on the next request")
        XCTAssertEqual(store.state.removedForNowIds, [request.id])
        XCTAssertNil(store.displayItem(id: request.id), "nothing keeps showing a request that was taken away")
        XCTAssertFalse(store.inboxSections().flatMap(\.items).contains { $0.id == request.id })
    }

    func testARemovedRequestIsNotANeighborOfTheOthers() async throws {
        await make()
        await link(.macOffline, of: MockData.homeMacId)
        await link(.macOffline, of: MockData.officeMacId)
        let open = try item("req-permission")
        store.openFromList(open.id)
        let neighbor = try XCTUnwrap(store.adjacentRequest(to: open.id, direction: 1))

        await store.removeForNow(try row(neighbor))
        await eventually("the neighbor is off") { self.store.item(id: neighbor) == nil }

        XCTAssertNotEqual(store.adjacentRequest(to: open.id, direction: 1), neighbor)
        XCTAssertEqual(store.inboxPath, [open.id], "the page that was open stays: it was another request that went")
    }

    func testNothingIsRemovedWhileTheMacIsReachable() async throws {
        await make()
        let request = try item("req-migration")

        await store.removeForNow(try row(request.id))

        XCTAssertEqual(store.pendingCount, 5)
        XCTAssertTrue(store.state.removedForNowIds.isEmpty)
    }

    func testTheDraftOfARemovedRequestIsKeptAndTheRequestReturnsWithTheMac() async throws {
        await make()
        let request = try item("req-migration")
        store.openFromList(request.id)
        let composer = try XCTUnwrap(store.composer(for: request))
        composer.setText("Half way through", question: 2)
        await link(.macOffline)

        await store.removeForNow(try row(request.id))
        await eventually("off the list") { self.store.pendingCount == 4 }
        XCTAssertEqual(drafts.draft(key: request.id)?.answers[2].text, "Half way through", "saved when the page closed")
        XCTAssertTrue(store.composer(for: request) === composer, "the form is still there for when it returns")

        await link(.online)
        await eventually("it returns") { self.store.pendingCount == 5 }
        let back = try item("req-migration")
        XCTAssertTrue(back.unread, "new to the list again")
        XCTAssertTrue(store.state.removedForNowIds.isEmpty)
        XCTAssertEqual(store.composer(for: back)?.answers[2].text, "Half way through")
        XCTAssertEqual(drafts.draft(key: request.id)?.answers[2].text, "Half way through")
    }

    /// A form closed after its request was taken off the lists (what `closed(id:)` does for a request that is gone) is not a
    /// form of a request that is over: its draft and the form stay.
    func testClosingTheFormOfARemovedRequestKeepsItsDraft() async throws {
        await make()
        let request = try item("req-migration")
        let composer = try XCTUnwrap(store.composer(for: request))
        composer.setText("Still mine", question: 2)
        await link(.macOffline)
        await store.removeForNow(try row(request.id))
        await eventually("off the list") { self.store.pendingCount == 4 }

        store.closed(id: request.id)

        XCTAssertEqual(drafts.draft(key: request.id)?.answers[2].text, "Still mine")
        XCTAssertEqual(composer.answers[2].text, "Still mine")
        await link(.online)
        await eventually("it returns") { self.store.pendingCount == 5 }
        XCTAssertEqual(store.composer(for: try item("req-migration"))?.answers[2].text, "Still mine")
    }

    /// One Mac coming back brings back its own requests only.
    func testAMacBringsBackItsOwnRequestsOnly() async throws {
        await make()
        let home = try item("req-migration")
        let office = try item("req-select")
        await link(.macOffline, of: MockData.homeMacId)
        await link(.macOffline, of: MockData.officeMacId)
        await store.removeForNow(try row(home.id))
        await store.removeForNow(try row(office.id))
        await eventually("both off") { self.store.pendingCount == 3 }

        await link(.online, of: MockData.officeMacId)
        await eventually("the office one returns") { self.store.pendingCount == 4 }

        XCTAssertEqual(store.state.removedForNowIds, [home.id])
        XCTAssertNotNil(store.state.inbox.first { $0.id == office.id })
    }

    /// With every request removed and no Mac reachable the list has a reason for being empty, and it is not "nothing waiting".
    func testTheListSaysItCannotReachTheMacsWhenEverythingWasRemoved() async throws {
        await make()
        await link(.macOffline, of: MockData.homeMacId)
        await link(.macOffline, of: MockData.officeMacId)
        for request in store.state.inbox { await store.removeForNow(try row(request.id)) }
        await eventually("all off") { self.store.pendingCount == 0 }

        XCTAssertTrue(store.inboxSections().isEmpty)
        XCTAssertEqual(store.listReadiness, .unreachable)
        XCTAssertEqual(store.state.removedForNowIds.count, 5)
    }

    /// A tapped notification of a request that was removed opens a page that says the Mac cannot be reached, not "unavailable":
    /// the request is not gone, and it shows up when the Mac is back.
    func testTheNotificationOfARemovedRequestFindsAMacThatCannotBeReached() async throws {
        await make()
        let request = try item("req-migration")
        await link(.macOffline)
        await store.removeForNow(try row(request.id))
        await eventually("off the list") { self.store.pendingCount == 4 }

        XCTAssertNil(store.displayItem(id: request.id))
        XCTAssertEqual(store.missingRequest(id: request.id), .unreachable)

        await link(.online)
        await eventually("it returns") { self.store.item(id: request.id) != nil }
    }

    func testTheQuestionGoesWithTheOfflineMacAndWithThePage() async throws {
        await make()
        let request = try item("req-migration")
        await link(.macOffline)
        store.removalPrompt = request.id

        await link(.online)
        await eventually("the question is gone") { self.store.removalPrompt == nil }

        await link(.macOffline)
        store.openFromList(request.id)
        store.removalPrompt = request.id
        store.inboxPath = []
        XCTAssertNil(store.removalPrompt, "closing the page withdraws it")
    }
}
