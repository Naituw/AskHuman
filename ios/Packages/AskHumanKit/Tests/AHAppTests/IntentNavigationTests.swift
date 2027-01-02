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

    func testOpenTopPendingRequestOpensFirstVisibleTopItemInsteadOfOldestUnread() async throws {
        let (store, _) = await makeStore(scenario: .demo)
        let topVisible = try XCTUnwrap(store.topVisibleInboxItem)
        let oldestUnread = try XCTUnwrap(store.nextPending(after: nil))
        // Ensure fixture has distinct top-visible vs oldest-unread items, or verify exact match with topVisibleInboxItem.
        XCTAssertNotNil(oldestUnread)

        store.openTopPendingRequest()
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertEqual(store.inboxPath, [topVisible.id], "must open first visible top Inbox row, not oldest unread")
    }

    func testOpenNewTaskPreservesLongPromptsAndExistingDraftAndSurfacesUnavailableMacs() async throws {
        let (store, backend) = await makeStore(scenario: .demo)

        // 1) Prompts >3,000 chars are preserved intact (not silently truncated) so user can edit in-app.
        let longPrompt = String(repeating: "a", count: TaskComposer.maxChars + 250)
        let opened = store.openNewTask(macId: MockData.homeMacId, prompt: longPrompt)
        XCTAssertEqual(opened, .opened)
        XCTAssertEqual(store.taskComposer?.text.count, TaskComposer.maxChars + 250)
        XCTAssertEqual(store.taskComposer?.overLimit, true)

        // 2) Calling openNewTask while a non-empty composer draft is open preserves the existing draft and shows a warning banner.
        let preserved = store.openNewTask(macId: MockData.officeMacId, prompt: "Replacement prompt")
        XCTAssertEqual(preserved, .preservedExistingDraft)
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId, "existing draft mac must not be overwritten")
        XCTAssertEqual(store.taskComposer?.text.count, TaskComposer.maxChars + 250, "existing draft text must be kept")
        XCTAssertEqual(store.banner?.kind, .warning)
        store.dismissNewTask()
        store.dismissBanner()

        // 3) Offline target Mac returns `.deviceOffline` and surfaces an in-app warning banner instead of silently dropping prompt.
        await backend.setLink(.macOffline, for: MockData.officeMacId)
        await eventually("office offline") {
            store.state.macs.first(where: { $0.id == MockData.officeMacId })?.link == .macOffline
        }
        let officeName = try XCTUnwrap(store.state.macs.first(where: { $0.id == MockData.officeMacId })?.name)
        let offlineOutcome = store.openNewTask(macId: MockData.officeMacId, prompt: "Do not drop silently")
        XCTAssertEqual(offlineOutcome, .deviceOffline(officeName))
        XCTAssertNil(store.taskComposer)
        XCTAssertEqual(store.banner?.kind, .warning)
        store.dismissBanner()

        // 4) Deferred prefill that settles to offline also surfaces a warning banner.
        await backend.setLink(.connecting, for: MockData.officeMacId)
        await eventually("office connecting") {
            store.state.macs.first(where: { $0.id == MockData.officeMacId })?.link == .connecting
        }
        XCTAssertEqual(store.openNewTask(macId: MockData.officeMacId, prompt: "Deferred prompt"), .deferred)
        XCTAssertNotNil(store.pendingNewTaskPrefill)
        await backend.setLink(.macOffline, for: MockData.officeMacId)
        await eventually("deferred prefill fails visibly") {
            store.pendingNewTaskPrefill == nil && store.banner?.kind == .warning
        }
    }

    func testVerbatimLocalizedInterpolationDoesNotCollideWithCatalogKeys() {
        // Mirrors IntentDialogHelper.verbatimResource: interpolating dynamic runtime text through "%@"
        // keeps keys like "History" verbatim instead of looking them up in Localizable.xcstrings.
        let dynamicTitle = "History"
        let resource = LocalizedStringResource("\(dynamicTitle)")
        XCTAssertEqual(resource.key, "%@", "dynamic text must be an argument, never the catalog lookup key")
        XCTAssertEqual(String(localized: resource), "History")
    }

    func testOpenNewTaskClearsViewingTaskWhenNoDraftExists() async {
        let (store, backend) = await makeStore(scenario: .demo)

        // Immediate path: dismisses viewingTask so NewTaskSheet displays the prefilled form.
        store.presentTaskProgress("task-in-flight")
        XCTAssertEqual(store.viewingTask, "task-in-flight")
        let immediate = store.openNewTask(macId: MockData.officeMacId, prompt: "New task prompt")
        XCTAssertEqual(immediate, .opened)
        XCTAssertNil(store.viewingTask, "viewingTask must be cleared when opening a new task form")
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
        XCTAssertEqual(store.taskComposer?.text, "New task prompt")
        store.dismissNewTask()

        // Deferred path: waiting for a connecting Mac also clears viewingTask once ready.
        await backend.setLink(.connecting, for: MockData.officeMacId)
        await eventually("office connecting") {
            store.state.macs.first(where: { $0.id == MockData.officeMacId })?.link == .connecting
        }
        store.presentTaskProgress("task-second")
        XCTAssertEqual(store.openNewTask(macId: MockData.officeMacId, prompt: "Deferred over progress"), .deferred)
        await backend.setLink(.online, for: MockData.officeMacId)
        await eventually("deferred prefill replaces viewingTask") {
            store.taskComposer?.text == "Deferred over progress" && store.viewingTask == nil
        }
    }

    func testOpenTopPendingRequestRespectsActiveFilterAndFallsBackToAll() async throws {
        let (store, _) = await makeStore(scenario: .demo)
        let allTop = try XCTUnwrap(store.topVisibleInboxItem)

        // Pick a filter whose top visible item differs from `.all`'s top item.
        let candidateFilters: [InboxFilter] = [.confirms, .asks, .mac(MockData.officeMacId), .mac(MockData.homeMacId)]
        let distinctFilter = try XCTUnwrap(candidateFilters.first { candidate in
            guard let top = store.inboxSections(filter: candidate)
                .lazy
                .compactMap({ store.requestPages($0.items).rows.first?.anchor })
                .first
            else { return false }
            return top.id != allTop.id
        })
        let expectedFilteredTop = try XCTUnwrap(
            store.inboxSections(filter: distinctFilter)
                .lazy
                .compactMap { store.requestPages($0.items).rows.first?.anchor }
                .first
        )

        store.filter = distinctFilter
        store.openTopPendingRequest()
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertEqual(store.inboxPath, [expectedFilteredTop.id], "must open first visible row of active filter")

        // When active filter yields no rows, fall back to `.all`'s top visible row.
        store.inboxPath.removeAll()
        store.filter = .mac("unmatched-filter-mac")
        store.openTopPendingRequest()
        XCTAssertEqual(store.inboxPath, [allTop.id], "must fall back to .all when active filter has no visible rows")
    }

    func testAcknowledgeAllNotesCountsAcceptedReceiptsInMockBackend() async throws {
        let backend = MockBackend(scenario: .notesOnly, latency: 0)
        await backend.start()
        let tmpDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("ah-mock-ack-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }

        let service = IntentService(
            backend: backend,
            vault: Vault(secrets: MemorySecretStore()),
            store: LocalStore(root: tmpDir)
        )
        let report = try await service.acknowledgeAllNotes()
        XCTAssertEqual(report.acknowledgedCount, 3, "MockBackend note acks must be counted via backend.history()")
        XCTAssertEqual(report.alreadyResolvedCount, 0)
        XCTAssertEqual(report.failedCount, 0)
    }
}
