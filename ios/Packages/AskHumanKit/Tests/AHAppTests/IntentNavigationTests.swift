import XCTest
@testable import AHCore
@testable import AHMock
@testable import AHProtocol
@testable import AHStore

/// Tests foreground AppIntent navigation and safe New Task prefill routing on `AppStore`.
@MainActor
final class IntentNavigationTests: XCTestCase {
    private func makeStore(scenario: MockBackend.Scenario = .demo, syncDelay: Double? = nil) async -> (AppStore, MockBackend) {
        let backend = MockBackend(scenario: scenario, latency: 0, syncDelay: syncDelay)
        let suite = UserDefaults(suiteName: "ah.test.nav.\(UUID().uuidString)")!
        let store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: suite)
        await store.start()
        await eventually("store has initial state") { store.hasState }
        return (store, backend)
    }

    func testOpenSectionAndPendingQuestionAndAgentSession() async {
        let (store, _) = await makeStore(scenario: .demo)

        store.tab = .todos
        XCTAssertEqual(store.tab, .todos)
        store.tab = .history
        XCTAssertEqual(store.tab, .history)
        store.tab = .macs
        XCTAssertEqual(store.tab, .macs)

        // Open top pending item.
        store.openTopPendingRequest()
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertEqual(store.inboxPath.count, 1)

        // Open specific agent session.
        let agent = try! XCTUnwrap(store.state.agents.first)
        store.openAgent(macId: agent.macId, agentKey: agent.agentKey)
        XCTAssertEqual(store.tab, .agents)
        XCTAssertEqual(store.agentPath, [agent.id])
    }

    func testOpenTopPendingRequestLeavesUserOnInboxWhenEmpty() async {
        let (store, _) = await makeStore(scenario: .caughtUp)
        store.tab = .macs
        store.openTopPendingRequest()
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertTrue(store.inboxPath.isEmpty)
    }

    func testOpenNewTaskPrefillsDeviceAndPromptWithoutAutoSubmitting() async {
        let (store, backend) = await makeStore(scenario: .demo)
        store.openNewTask(macId: MockData.officeMacId, prompt: "  Add AppIntents unit tests  ")

        XCTAssertEqual(store.tab, .agents)
        XCTAssertTrue(store.isTaskSheetPresented)
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
        XCTAssertEqual(store.taskComposer?.text, "Add AppIntents unit tests")
        XCTAssertNil(store.taskComposer?.permissionChoice, "permission selection remains manual")
        XCTAssertNil(store.viewingTask, "task must never auto-launch without manual review and Face ID")
        let created = await backend.createdTasks
        XCTAssertTrue(created.isEmpty)
    }

    func testOpenNewTaskQueuesPrefillDuringColdSyncAndOpensWhenMacConnects() async {
        let (store, backend) = await makeStore(scenario: .demo)
        await backend.setLink(.connecting, for: MockData.homeMacId)
        await backend.setLink(.connecting, for: MockData.officeMacId)
        await eventually("macs connecting") { store.taskMacs.isEmpty }

        store.openNewTask(macId: MockData.homeMacId, prompt: "Investigate flaky test")
        XCTAssertEqual(store.tab, .agents)
        XCTAssertNil(store.taskComposer, "waits for target Mac to finish connecting")
        XCTAssertEqual(
            store.pendingNewTaskPrefill,
            PendingNewTaskPrefill(macId: MockData.homeMacId, prompt: "Investigate flaky test")
        )

        await backend.setLink(.online, for: MockData.homeMacId)
        await eventually("prefill consumed once online") { store.taskComposer != nil }
        XCTAssertNil(store.pendingNewTaskPrefill)
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
        XCTAssertEqual(store.taskComposer?.text, "Investigate flaky test")
    }

    func testOpenNewTaskPreservesPrefillBeforeForegroundForOfflineDirectMac() async {
        let (store, backend) = await makeStore(scenario: .demo)
        // Simulate cold launch before `scenePhase == .active`: Direct Mac reports `.macOffline` while backgrounded.
        await backend.setForeground(false)
        await backend.setLink(.macOffline, for: MockData.homeMacId)
        await eventually("backgrounded offline state") {
            !store.state.foreground && store.state.macs.first(where: { $0.id == MockData.homeMacId })?.link == .macOffline
        }

        store.openNewTask(macId: MockData.homeMacId, prompt: "Cold direct prompt")
        XCTAssertEqual(store.tab, .agents)
        XCTAssertNil(store.taskComposer)
        XCTAssertEqual(
            store.pendingNewTaskPrefill,
            PendingNewTaskPrefill(macId: MockData.homeMacId, prompt: "Cold direct prompt"),
            "must NOT drop prefill while app has not entered foreground yet"
        )

        // Foreground connects the Mac and consumes the deferred prefill.
        await backend.setLink(.connecting, for: MockData.homeMacId)
        await backend.setForeground(true)
        await eventually("foreground connecting keeps prefill") {
            store.state.foreground && store.pendingNewTaskPrefill != nil
        }
        await backend.setLink(.online, for: MockData.homeMacId)
        await eventually("direct prefill opens once online") { store.taskComposer != nil }
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
        XCTAssertEqual(store.taskComposer?.text, "Cold direct prompt")
    }

    func testOpenTopPendingRequestWaitsForColdLaunchInitialInbox() async {
        let backend = MockBackend(scenario: .demo, latency: 0)
        let suite = UserDefaults(suiteName: "ah.test.nav.cold.\(UUID().uuidString)")!
        let store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: suite)

        // Cold launch: intent fires before `store.start()` delivers the first EngineState snapshot.
        XCTAssertFalse(store.hasState)
        store.openTopPendingRequest()
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertTrue(store.pendingOpenTopRequest)
        XCTAssertTrue(store.inboxPath.isEmpty)

        await store.start()
        await eventually("top pending request opens after initial state") { store.inboxPath.count == 1 }
        XCTAssertFalse(store.pendingOpenTopRequest)
    }
}
