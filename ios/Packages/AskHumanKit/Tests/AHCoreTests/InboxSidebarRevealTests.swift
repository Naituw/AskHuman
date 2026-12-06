import XCTest
import AHProtocol
import AHStore
@testable import AHCore

/// Verifies when `AppStore.inboxSidebarRevealTick` increments to reveal a dismissed Inbox sidebar
/// without auto-opening requests or interrupting active reading.
@MainActor
final class InboxSidebarRevealTests: XCTestCase {
    private func make(preloaded: [RequestView] = []) async -> (Harness, AppStore) {
        let h = Harness(collectEvents: false)
        for request in preloaded { await h.mac.deliver(request) }
        let store = AppStore(
            backend: h.engine, drafts: MemoryDraftStore(),
            defaults: UserDefaults(suiteName: "ah-sidebar-reveal-" + UUID().uuidString)!
        )
        await store.start()
        await store.setForeground(true)
        await h.pair()
        await eventually("the screen to finish syncing") { store.state.macs.first?.link == .online }
        return (h, store)
    }

    func testLiveArrivalsOnIdleInboxRevealSidebarForEmptyAndNonEmptyQueuesWithoutOpening() async {
        let (h, store) = await make()
        XCTAssertEqual(store.pendingCount, 0)
        let baseline = store.inboxSidebarRevealTick

        // 0 → 1 live arrival on idle Inbox increments once and does not auto-open or mark seen.
        let first = sampleAsk()
        await h.mac.deliver(first)
        await eventually("first live arrival") { store.pendingCount == 1 && store.arrivalTick == 1 }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline + 1)
        XCTAssertTrue(store.inboxPath.isEmpty, "must not auto-open the incoming request")
        XCTAssertTrue(store.state.inbox.first { $0.requestId == first.id }?.unread == true)

        // 1 → 2 live arrival while still idle on Inbox increments again (e.g. if user dismissed sidebar).
        let second = sampleAsk()
        await h.mac.deliver(second)
        await eventually("second live arrival") { store.pendingCount == 2 && store.arrivalTick == 2 }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline + 2)
        XCTAssertTrue(store.inboxPath.isEmpty)
    }

    func testLiveArrivalWhileReadingARequestDoesNotRevealSidebar() async {
        let initial = sampleAsk()
        let (h, store) = await make(preloaded: [initial])
        await eventually("initial backlog") { store.pendingCount == 1 }
        let firstItem = try! XCTUnwrap(store.state.inbox.first)
        store.openFromList(firstItem.id)
        let baseline = store.inboxSidebarRevealTick

        let incoming = sampleAsk()
        await h.mac.deliver(incoming)
        await eventually("incoming arrival") { store.pendingCount == 2 && store.arrivalTick == 1 }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline, "must not interrupt while reading a request")
    }

    func testLiveArrivalOnAnotherTabDoesNotRevealInboxSidebar() async {
        let (h, store) = await make()
        store.tab = .agents
        let baseline = store.inboxSidebarRevealTick

        let incoming = sampleAsk()
        await h.mac.deliver(incoming)
        await eventually("incoming arrival on agents tab") { store.pendingCount == 1 && store.arrivalTick == 1 }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline, "must only reveal while on Inbox tab")
    }

    func testBackgroundRecoveryFromEmptyRevealsSidebarOnReturn() async {
        let (h, store) = await make()
        let baseline = store.inboxSidebarRevealTick

        await store.setForeground(false)
        let missed = sampleAsk()
        await h.mac.deliver(missed)
        // Stay quiet while backgrounded.
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline)

        await store.setForeground(true)
        await eventually("return snapshot with missed request") {
            store.pendingCount == 1 && store.state.macs.first?.link == .online
        }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline + 1, "returning from background 0 → 1 must reveal sidebar")
        XCTAssertEqual(store.arrivalTick, 0, "missed backlog still does not play live arrival animation")
        XCTAssertTrue(store.inboxPath.isEmpty)
    }

    func testInactiveRecoveryFromEmptyRevealsSidebarWhenActiveAgain() async {
        let (h, store) = await make()
        let baseline = store.inboxSidebarRevealTick

        await store.setInactive()
        let missed = sampleAsk()
        await h.mac.deliver(missed)
        await eventually("request arrives while inactive") { store.pendingCount == 1 }
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline, "must defer reveal while scene is inactive")

        await store.setForeground(true)
        XCTAssertEqual(store.inboxSidebarRevealTick, baseline + 1, "must reveal sidebar once scene becomes active again")
    }

    func testMacReconnectFromEmptyRevealsSidebar() async {
        let (h, store) = await make()
        let baseline = store.inboxSidebarRevealTick

        await h.mac.publishPresence(online: false)
        await eventually("Mac offline") { store.state.macs.first?.link == .macOffline }
        let backlog = sampleAsk()
        await h.mac.deliver(backlog, to: "not-paired")
        await h.mac.publishPresence(online: true)
        await eventually("reconnect snapshot") { store.pendingCount == 1 && store.state.macs.first?.link == .online }

        XCTAssertEqual(store.inboxSidebarRevealTick, baseline + 1, "disconnect recovery 0 → 1 must reveal sidebar")
        XCTAssertTrue(store.inboxPath.isEmpty)
    }

    func testOpeningNotificationBeforeForegroundClearsPendingReveal() async {
        let (h, store) = await make()
        let baseline = store.inboxSidebarRevealTick

        await store.setInactive()
        let missed = sampleAsk()
        await h.mac.deliver(missed)
        await eventually("request arrives while inactive") { store.pendingCount == 1 }
        let item = try! XCTUnwrap(store.state.inbox.first)
        // User taps the notification before the scene finishes returning to active foreground.
        store.open(macId: item.macId, requestId: item.requestId)
        await store.setForeground(true)

        XCTAssertEqual(store.inboxSidebarRevealTick, baseline, "opening a request must cancel any pending sidebar reveal")
    }
}
