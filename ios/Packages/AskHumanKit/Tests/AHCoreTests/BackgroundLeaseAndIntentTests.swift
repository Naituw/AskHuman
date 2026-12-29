import CryptoKit
import Network
import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// End-to-end tests for unified `PhoneEngine` background command leases, `Resync("away")`
/// confirmation, Focus Filter state machine, local urgent notifications, Todo intents
/// (failover/idempotency/cache), note-only batch ack, session away, and read-only queries.
final class BackgroundLeaseAndIntentTests: XCTestCase {
    private func makePreferences() -> (UserDefaults, IntentPreferences, String) {
        let suiteName = "ah.test.intents.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defaults.removePersistentDomain(forName: suiteName)
        return (defaults, IntentPreferences(defaults: defaults), suiteName)
    }

    private func makeService(
        _ h: Harness,
        preferences: IntentPreferences? = nil,
        onUrgentChanged: (@Sendable (Bool) async -> Void)? = nil
    ) -> IntentService {
        IntentService(
            backend: h.engine,
            vault: h.vault,
            store: h.store,
            preferences: preferences ?? makePreferences().1,
            clock: h.clock,
            onUrgentNotificationsChanged: onUrgentChanged
        )
    }

    private func pairSecondMac(_ h: Harness, macName: String = "Office Mac", caps: Caps) async -> TestMac {
        let second = TestMac(broker: h.broker, user: "u1", clock: h.clock, macName: macName)
        second.caps = caps
        await second.start(password: "pw")
        let code = second.startPairing(password: "pw")
        await h.engine.startPairing(code: code)
        await eventually("second Mac knock") { second.sas != nil }
        await second.allow()
        await eventually("second pairing done") {
            if case .done = await h.state().pairing?.stage { return true }
            return false
        }
        await h.engine.finishPairing()
        await eventually("second Mac online") {
            await h.state().macs.first(where: { $0.id == second.macId })?.link == .online
        }
        return second
    }

    private func makeNote(id: String = Bytes.newId(), awayReport: Bool = false) -> RequestView {
        var view = sampleAsk(id: id, text: awayReport ? "Away summary" : "Heads up note", options: ["Received"])
        view.ask?.questions[0].text = ""
        view.ask?.selectOnly = true
        view.ask?.isNote = true
        view.ask?.awayReport = awayReport
        view.ask?.replyMode = "interject"
        return view
    }

    /// Drives the manual clock in the background while an async operation runs under a lease.
    private func runWithClock<T: Sendable>(
        _ h: Harness,
        step: TimeInterval = 0.05,
        _ operation: @escaping @Sendable () async throws -> T
    ) async throws -> T {
        let driver = Task {
            while !Task.isCancelled {
                await h.clock.advance(by: step)
                try? await Task.sleep(nanoseconds: 2_000_000)
            }
        }
        do {
            let value = try await operation()
            driver.cancel()
            _ = await driver.result
            return value
        } catch {
            driver.cancel()
            _ = await driver.result
            throw error
        }
    }

    // MARK: 1. Background command lease lifecycle

    func testBackgroundCommandLeasePublishesFgZeroAndDisconnectsOnRelease() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        await h.pair()
        await eventually("initial away state") { await h.state().macs.first?.away != nil }

        // Enter background and confirm full disconnect.
        await h.engine.setForeground(false)
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)

        let observed = try await runWithClock(h) {
            try await h.engine.withBackgroundLease(macIds: nil, readiness: [.inbox, .away], timeout: 10) { snapshot in
                let presence = h.presence(of: h.phoneId)
                let connected = h.phone.isConnected
                return (snapshot, presence, connected)
            }
        }

        XCTAssertTrue(observed.2, "broker connects during background lease")
        XCTAssertEqual(observed.1?.o, 1)
        XCTAssertEqual(observed.1?.fg, 0, "headless command lease must NEVER publish fg == 1")
        XCTAssertEqual(observed.0.readyMacIds, [h.mac.macId])
        XCTAssertFalse(observed.0.timedOut)
        XCTAssertNotNil(observed.0.state.macs.first?.away)

        // Lease released while still backgrounded -> clean goodbye.
        XCTAssertFalse(h.phone.isConnected, "final lease release calls goodbye()")
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)
    }

    func testBackgroundLeaseRefCountAndForegroundTransition() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        await h.pair()
        await h.engine.setForeground(false)
        XCTAssertFalse(h.phone.isConnected)

        let tokenA = await h.engine.acquireBackgroundLease(macIds: [h.mac.macId])
        let tokenB = await h.engine.acquireBackgroundLease(macIds: nil)
        let snap = try await runWithClock(h) {
            await h.engine.waitForReadiness(macIds: nil, readiness: .away, timeout: 10)
        }
        XCTAssertEqual(snap.readyMacIds, [h.mac.macId])
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)

        // Releasing first lease must keep connection alive for second lease.
        await h.engine.releaseBackgroundLease(tokenA)
        XCTAssertTrue(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)

        // Transitioning into foreground upgrades presence to fg: 1 and keeps connection after lease B ends.
        await h.engine.setForeground(true)
        await eventually("foreground presence") { h.presence(of: h.phoneId)?.fg == 1 }
        await h.engine.releaseBackgroundLease(tokenB)
        XCTAssertTrue(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 1)
    }

    func testBackgroundLeaseTimesOutCleanlyAndDisconnects() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        await h.pair()
        await h.engine.setForeground(false)
        h.mac.autoHello = false

        let snapshot = try await runWithClock(h, step: 0.25) {
            try await h.engine.withBackgroundLease(macIds: [h.mac.macId], readiness: .away, timeout: 1.5) { snap in
                snap
            }
        }

        XCTAssertTrue(snapshot.timedOut)
        XCTAssertTrue(snapshot.readyMacIds.isEmpty)
        XCTAssertEqual(snapshot.unreachableMacIds, [h.mac.macId])
        XCTAssertFalse(h.phone.isConnected, "timed-out lease still releases cleanly via goodbye()")
    }

    // MARK: 2. AwaySet + Resync("away") confirmation & Pause safety invariant

    func testSetAwayConfirmedWorksInBackgroundAndHandlesUnchangedRevNoOp() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        // Replicate deployed Mac gateway: fg == 0 skips broadcasting away.state on away.set,
        // and no-op away.set leaves awayRev unchanged.
        h.mac.answersAway = false
        h.mac.skipAwayRevBumpOnNoOp = true
        await h.pair()
        await eventually("initial away") { await h.state().macs.first?.away != nil }
        await h.engine.setForeground(false)

        let service = makeService(h)
        let first = try await runWithClock(h) {
            try await service.setAwayMode(action: .on, note: "  in a meeting  ", targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(first.applied.count, 1)
        XCTAssertEqual(first.applied.first?.status, .applied(.away))
        XCTAssertEqual(h.mac.awayGlobal?.note, "in a meeting")
        XCTAssertGreaterThanOrEqual(h.mac.count(Resync.type), 1, "follows AwaySet with Resync(away)")
        XCTAssertFalse(h.phone.isConnected)

        let revBeforeNoOp = h.mac.awayRev
        // Exact no-op: Mac does NOT bump awayRev; phone must observe unchanged rev before rev <= last drop.
        let second = try await runWithClock(h) {
            try await service.setAwayMode(action: .on, note: "in a meeting", targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(h.mac.awayRev, revBeforeNoOp, "no-op left awayRev unchanged on Mac")
        XCTAssertEqual(second.applied.count, 1)
        XCTAssertEqual(second.applied.first?.status, .applied(.away))
        XCTAssertFalse(h.phone.isConnected)

        // Toggle switches Away OFF.
        let toggled = try await runWithClock(h) {
            try await service.setAwayMode(action: .toggle, note: nil, targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(toggled.requestedMode, .normal)
        XCTAssertEqual(toggled.applied.first?.status, .applied(.normal))
        XCTAssertNil(h.mac.awayGlobal)
    }

    func testSetAwayModePreservesManualPauseWhileSetComputerModeControlsPause() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = true
        h.mac.answersAway = false
        h.mac.preservePauseOnAwayOnly = true
        h.mac.skipAwayRevBumpOnNoOp = true
        await h.pair()
        await eventually("paused state") { await h.state().macs.first?.away?.muteAll == true }
        await h.engine.setForeground(false)

        let service = makeService(h)
        let offReport = try await runWithClock(h) {
            try await service.setAwayMode(action: .off, targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(offReport.preservedPaused.count, 1)
        XCTAssertEqual(h.mac.muteAll, true, "muteAll == nil must NEVER clear manual Pause")
        let sentAwaySet = try XCTUnwrap(h.mac.received(AwaySet.type).last?.body(as: AwaySet.self))
        XCTAssertNil(sentAwaySet.muteAll)

        // Full 3-state SetComputerModeIntent explicitly transitions Paused -> Normal -> Paused.
        let normalReport = try await runWithClock(h) {
            try await service.setComputerMode(mode: .normal, targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(normalReport.applied.first?.status, .applied(.normal))
        XCTAssertEqual(h.mac.muteAll, false)

        let pauseReport = try await runWithClock(h) {
            try await service.setComputerMode(mode: .paused, targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(pauseReport.applied.first?.status, .applied(.paused))
        XCTAssertEqual(h.mac.muteAll, true)
    }

    func testMultiMacPartialReachabilityAppliesToOnlineAndNeverQueuesOffline() async throws {
        let h = Harness()
        let caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.caps = caps
        h.mac.muteAll = false
        h.mac.answersAway = false
        await h.pair()

        let macB = await pairSecondMac(h, macName: "Office Mac", caps: caps)
        macB.muteAll = false
        macB.answersAway = false
        await macB.publishPresence(online: false)
        await eventually("macB offline") {
            await h.state().macs.first(where: { $0.id == macB.macId })?.link == .macOffline
        }
        await h.engine.setForeground(false)

        let service = makeService(h)
        let report = try await runWithClock(h) {
            try await service.setAwayMode(action: .on, note: "errands", targetMacIds: nil, timeout: 10)
        }
        XCTAssertEqual(report.applied.map(\.macId), [h.mac.macId])
        XCTAssertEqual(report.unreachable.map(\.macId), [macB.macId])
        XCTAssertEqual(h.mac.awayGlobal?.note, "errands")
        XCTAssertEqual(macB.count(AwaySet.type), 0, "offline device must never receive queued away writes")
        macB.stop()
    }

    // MARK: 3. Focus Filter state machine

    func testFocusFilterSmartRestorePreservesManualAwayAndPause() async throws {
        let h = Harness()
        let caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.caps = caps
        h.mac.muteAll = false
        h.mac.answersAway = false
        h.mac.preservePauseOnAwayOnly = true
        h.mac.skipAwayRevBumpOnNoOp = true
        await h.pair()

        let macB = await pairSecondMac(h, macName: "Studio Mac", caps: caps)
        macB.muteAll = false
        macB.awayGlobal = AwayGlobal(sinceMs: 1_000, note: "manual away")
        macB.answersAway = false
        macB.preservePauseOnAwayOnly = true
        macB.skipAwayRevBumpOnNoOp = true
        await macB.changeAway { _, _ in }
        await h.engine.setForeground(false)

        let service = makeService(h)

        // Focus ON: macA (Normal) -> Away("focus"); macB (manual Away) -> skipped, NOT claimed by Focus.
        let onReport = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "focus", alwaysReturnToNormalOnExit: false),
                timeout: 10
            )
        }
        XCTAssertEqual(onReport.phase, .activated)
        XCTAssertEqual(onReport.changedMacIds, [h.mac.macId])
        XCTAssertEqual(onReport.skippedManualMacIds, [macB.macId])
        XCTAssertEqual(h.mac.awayGlobal?.note, "focus")
        XCTAssertEqual(macB.awayGlobal?.note, "manual away")
        XCTAssertEqual(Set((h.store.focusFilterState()?.appliedDevices ?? [:]).keys), [h.mac.macId])

        // Focus OFF (default invocation): reverts macA back to Normal, leaves manual macB untouched!
        let offReport = try await runWithClock(h) {
            try await service.applyFocusFilter(FocusFilterRequest(), timeout: 10)
        }
        XCTAssertEqual(offReport.phase, .deactivated)
        XCTAssertEqual(offReport.changedMacIds, [h.mac.macId])
        XCTAssertNil(h.mac.awayGlobal)
        XCTAssertEqual(macB.awayGlobal?.note, "manual away", "manual Away must never be clobbered on Focus exit")
        XCTAssertNil(h.store.focusFilterState())

        // Focus ON again, then user manually escalates macA to Paused while Focus is active.
        _ = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "meeting", targetMacIds: [h.mac.macId]),
                timeout: 10
            )
        }
        XCTAssertEqual(h.mac.awayGlobal?.note, "meeting")
        h.mac.muteAll = true
        h.mac.awayGlobal = nil
        h.mac.awayRev += 1

        // Focus OFF must detect manual Pause override and NOT revert macA!
        let manualPauseOff = try await runWithClock(h) {
            try await service.applyFocusFilter(FocusFilterRequest(), timeout: 10)
        }
        XCTAssertTrue(manualPauseOff.changedMacIds.isEmpty)
        XCTAssertEqual(manualPauseOff.skippedManualMacIds, [h.mac.macId])
        XCTAssertEqual(h.mac.muteAll, true, "manual Pause enabled during Focus must not be reverted")
        macB.stop()
    }

    func testFocusFilterExplicitAlwaysReturnToNormalResetsEvenManualModes() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        h.mac.awayGlobal = AwayGlobal(sinceMs: 1_000, note: "manual")
        h.mac.answersAway = false
        h.mac.skipAwayRevBumpOnNoOp = true
        await h.pair()
        await h.engine.setForeground(false)

        let service = makeService(h)
        // Focus ON with explicit opt-in `alwaysReturnToNormalOnExit = true`.
        _ = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "sleep", alwaysReturnToNormalOnExit: true),
                timeout: 10
            )
        }
        XCTAssertEqual(h.store.focusFilterState()?.alwaysRestoreNormal, true)

        // Focus OFF arrives with default params (`alwaysReturnToNormalOnExit == false`) — must honor persisted flag!
        let exitReport = try await runWithClock(h) {
            try await service.applyFocusFilter(FocusFilterRequest(), timeout: 10)
        }
        XCTAssertEqual(exitReport.phase, .deactivated)
        XCTAssertEqual(exitReport.changedMacIds, [h.mac.macId])
        XCTAssertNil(h.mac.awayGlobal)
        XCTAssertNil(h.store.focusFilterState())
    }

    func testFocusFilterUrgentNotificationsOverrideRestoresOfflineWithoutNetwork() async throws {
        let h = Harness()
        await h.pair()
        await h.engine.setForeground(false)
        try h.vault.setUrgentNotifications(true)

        let syncedValues = UrgentRecorder()
        let service = makeService(h) { enabled in await syncedValues.record(enabled) }

        // Focus ON: only urgent notifications changed -> zero network connection opened!
        let onReport = try await service.applyFocusFilter(
            FocusFilterRequest(computerMode: .unchanged, urgentNotifications: .off)
        )
        XCTAssertEqual(onReport.urgentNotificationsChangedTo, false)
        XCTAssertFalse(h.vault.urgentNotifications)
        XCTAssertFalse(h.phone.isConnected, "local-only Focus Filter must not open MQTT")

        // Focus OFF: restores previous value (`true`), still zero network!
        let offReport = try await service.applyFocusFilter(FocusFilterRequest())
        XCTAssertEqual(offReport.urgentNotificationsChangedTo, true)
        XCTAssertTrue(h.vault.urgentNotifications)
        XCTAssertFalse(h.phone.isConnected)

        // If user manually flips Urgent Notifications during Focus, Focus OFF preserves manual choice!
        _ = try await service.applyFocusFilter(FocusFilterRequest(computerMode: .unchanged, urgentNotifications: .off))
        XCTAssertFalse(h.vault.urgentNotifications)
        let toggled = try await service.setUrgentNotifications(.toggle)
        XCTAssertTrue(toggled)
        let secondOff = try await service.applyFocusFilter(FocusFilterRequest())
        XCTAssertNil(secondOff.urgentNotificationsChangedTo)
        XCTAssertTrue(h.vault.urgentNotifications, "manual flip during Focus must not be reverted")
        let recorded = await syncedValues.values
        XCTAssertEqual(recorded, [false, true, false, true])
    }

    // MARK: 4. Todos (iCloud failover, idempotent retry, offline cache)

    func testTodoIntentsReuseQuickTodoDefaultsICloudFailoverAndIdempotentRetry() async throws {
        let (defaults, prefs, suiteName) = makePreferences()
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let h = Harness()
        let caps = Caps(newTask: false, interject: false, watch: false, todos: true, away: false, binary: true)
        h.mac.caps = caps
        h.mac.todoProjectsReply = TodoProjects(
            rev: 1, mode: "icloud",
            projects: [TodoProjectRow(id: "proj-a", name: "SampleApp", repo: "example.invalid/sample/app", pending: 1, scope: "synced")]
        )
        await h.pair()

        let macB = await pairSecondMac(h, macName: "Studio Mac", caps: caps)
        macB.todoProjectsReply = TodoProjects(
            rev: 1, mode: "icloud",
            projects: [TodoProjectRow(id: "proj-b", name: "SampleApp", repo: "example.invalid/sample/app", pending: 1, scope: "synced")]
        )
        macB.todoLists["proj-b"] = ProjectTodos(
            id: "proj-b", rev: 1, name: "SampleApp",
            pending: [TodoItem(id: "t-existing", text: "Existing task")]
        )

        let service = makeService(h, preferences: prefs)

        // Refresh caches lightweight metadata (no raw filesystem paths) in LocalStore.
        let cached = try await runWithClock(h) { await service.refreshTodoProjects(timeout: 10) }
        XCTAssertEqual(cached.count, 1, "iCloud project deduplicated across both Macs")
        XCTAssertEqual(cached[0].id, CachedTodoProject.icloudKey(repo: "example.invalid/sample/app"))
        XCTAssertEqual(cached[0].name, "SampleApp")

        // Save QuickTodoComposer remembered default pointing to macA + icloudRepo.
        let remembered = QuickTodoTarget(
            macId: h.mac.macId, macName: h.mac.macName, projectId: "proj-a", projectName: "SampleApp",
            icloudRepo: "example.invalid/sample/app"
        )
        defaults.set(try JSONEncoder().encode(remembered), forKey: QuickTodoComposer.targetDefaultsKey)

        // Take primary Mac offline -> iCloud failover must route to macB using macB's projectId ("proj-b")!
        await h.mac.publishPresence(online: false)
        await eventually("macA offline") { await h.state().macs.first(where: { $0.id == h.mac.macId })?.link == .macOffline }
        await h.engine.setForeground(false)

        // Drop the first todo.op reply to verify idempotent retry reuses the exact same clientMsgId.
        let attempts = AttemptCounter()
        macB.todoAnswer = { op in
            if attempts.next() == 1 { return nil }
            return TodoAck(clientMsgId: op.clientMsgId, status: "ok", todoId: "t-added")
        }

        let added = try await runWithClock(h, step: 0.5) {
            try await service.addTodo(text: "  Verify Siri shortcut  ", project: nil, clientMsgId: "msg-idemp-1", timeout: 10)
        }
        XCTAssertEqual(added.todoId, "t-added")
        XCTAssertEqual(added.text, "Verify Siri shortcut")
        XCTAssertEqual(added.project.macId, macB.macId)
        XCTAssertEqual(added.project.projectId, "proj-b")
        XCTAssertEqual(macB.todoOps.count, 2, "retried once after timeout")
        XCTAssertEqual(macB.todoOps[0].clientMsgId, "msg-idemp-1")
        XCTAssertEqual(macB.todoOps[1].clientMsgId, "msg-idemp-1", "retry must preserve clientMsgId")

        // GetTodos & CompleteTodo via failover.
        macB.todoAnswer = nil
        let fetched = try await runWithClock(h) { try await service.getTodos(project: nil, timeout: 10) }
        XCTAssertEqual(fetched.items.map(\.todoId), ["t-existing"])

        let completed = try await runWithClock(h) {
            try await service.completeTodo(project: fetched.project, todoId: "t-existing", timeout: 10)
        }
        XCTAssertEqual(completed, .completed)
        XCTAssertEqual(macB.todoOps.last?.op, "complete")
        XCTAssertEqual(macB.todoOps.last?.todoId, "t-existing")

        // When ALL Macs are offline, addTodo fails cleanly with no offline write queue.
        await macB.publishPresence(online: false)
        do {
            _ = try await runWithClock(h) { try await service.addTodo(text: "Should fail", project: nil, timeout: 5) }
            XCTFail("expected icloudUnreachable")
        } catch let error as IntentServiceError {
            XCTAssertEqual(error, .icloudUnreachable)
        }
        macB.stop()
    }

    // MARK: 5. Note-only batch acknowledgement

    func testAcknowledgeAllNotesOnlyTouchesDraftFreeNotes() async throws {
        let h = Harness()
        h.mac.caps = Caps(
            newTask: false, interject: false, watch: false, away: true, binary: true, notes: true, batchNoteAck: true
        )
        h.mac.autoAckNoteBatches = true
        await h.pair()

        let note1 = makeNote(id: "note-1", awayReport: false)
        let note2 = makeNote(id: "note-2", awayReport: true)
        let draftedNote = makeNote(id: "note-draft", awayReport: false)
        let question = sampleAsk(id: "ask-1")
        let confirm = sampleConfirm(id: "confirm-1")

        for req in [note1, note2, draftedNote, question, confirm] {
            await h.mac.deliver(req)
        }
        await eventually("all 5 in inbox") { await h.state().inbox.count == 5 }

        // Save a reply draft on `draftedNote` so it must be skipped.
        h.store.saveDraft(Draft(answers: [DraftAnswer(text: "Draft reply")]), key: CachedRequest.key(h.mac.macId, draftedNote.id))
        await h.engine.setForeground(false)

        let service = makeService(h)
        let report = try await runWithClock(h) {
            try await service.acknowledgeAllNotes(targetMacIds: nil, timeout: 10)
        }

        XCTAssertEqual(report.acknowledgedCount, 2)
        XCTAssertEqual(report.skippedDraftCount, 1)
        XCTAssertEqual(report.failedCount, 0)

        let batch = try XCTUnwrap(h.mac.received(NoteAckBatch.type).first?.body(as: NoteAckBatch.self))
        XCTAssertEqual(Set(batch.requestIds), ["note-1", "note-2"])
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 0)
        XCTAssertEqual(h.mac.count(ConfirmDecide.type), 0)

        let remainingIds = Set(await h.state().inbox.map(\.requestId))
        XCTAssertEqual(remainingIds, ["note-draft", "ask-1", "confirm-1"])
        XCTAssertFalse(h.phone.isConnected)
    }

    // MARK: 6. Session away override & read-only status/list queries

    func testSetSessionAwayConfirmedAndStatusQueries() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true, notes: true)
        h.mac.muteAll = false
        h.mac.awayGlobal = AwayGlobal(sinceMs: 1_000, note: "lunch", replies: 4)
        h.mac.awayEscalated = 1
        h.mac.answersAway = false
        h.mac.skipAwayRevBumpOnNoOp = true
        h.mac.agents = [
            "claude:s1": AgentView(
                key: "claude:s1", kind: "claude", kindLabel: "Claude Code", sessionId: "s1",
                title: "Refactor intents", project: ProjectRef(key: "p", name: "SampleApp"),
                state: "working", startedAt: 1, lastActivityAt: 300, activeElapsedSecs: 10, turnSteps: 2,
                canInterject: CanInterject(ok: true), followed: false
            ),
            "codex:s2": AgentView(
                key: "codex:s2", kind: "codex", kindLabel: "Codex", sessionId: "s2",
                title: "Review tests", project: ProjectRef(key: "p", name: "SampleApp"),
                state: "waiting", startedAt: 1, lastActivityAt: 200, activeElapsedSecs: 5, turnSteps: 1,
                canInterject: CanInterject(ok: false), followed: false
            ),
            "claude:s3": AgentView(
                key: "claude:s3", kind: "claude", kindLabel: "Claude Code", sessionId: "s3",
                title: "Done work", project: ProjectRef(key: "p", name: "SampleApp"),
                state: "idle", startedAt: 1, lastActivityAt: 100, activeElapsedSecs: 1, turnSteps: 1,
                canInterject: CanInterject(ok: false), followed: false
            ),
        ]
        await h.pair()
        await h.mac.deliver(sampleAsk(id: "q-1"))
        await h.mac.deliver(makeNote(id: "n-1"))
        await eventually("synced inbox and agents") {
            let s = await h.state()
            return s.inbox.count == 2 && s.agents.count == 3
        }
        await h.engine.setForeground(false)

        let service = makeService(h)

        // Computer status query.
        let status = try await runWithClock(h) { try await service.computerStatus(timeout: 10) }
        XCTAssertTrue(status.isOnline)
        XCTAssertEqual(status.mode, .away)
        XCTAssertEqual(status.awayNote, "lunch")
        XCTAssertEqual(status.autoRepliesCount, 4)
        XCTAssertEqual(status.pendingQuestionsCount, 2)
        XCTAssertEqual(status.escalatedWaitingCount, 1)
        XCTAssertEqual(status.workingAgentsCount, 1)

        // Pending questions query (with and without notes).
        let questionsOnly = try await runWithClock(h) { try await service.pendingQuestions(includeNotes: false, timeout: 10) }
        XCTAssertEqual(questionsOnly.items.map(\.requestId), ["q-1"])
        let allPending = try await runWithClock(h) { try await service.pendingQuestions(includeNotes: true, timeout: 10) }
        XCTAssertEqual(Set(allPending.items.map(\.requestId)), ["q-1", "n-1"])

        // Active agents query with kind + state filters.
        let workingClaude = try await runWithClock(h) {
            try await service.activeAgents(macId: h.mac.macId, agentKind: "claude", stateFilter: .working, timeout: 10)
        }
        XCTAssertEqual(workingClaude.agents.map(\.agentKey), ["claude:s1"])

        let activeAll = try await runWithClock(h) {
            try await service.activeAgents(stateFilter: .active, timeout: 10)
        }
        XCTAssertEqual(Set(activeAll.agents.map(\.agentKey)), ["claude:s1", "codex:s2"])

        // Per-session away override with Resync("away") confirmation in background.
        let confirmedSession = try await runWithClock(h) {
            try await service.setSessionAway(
                macId: h.mac.macId, sessionId: "s1", setting: .away, note: "  keep shipping  ", timeout: 10
            )
        }
        XCTAssertEqual(confirmedSession.sessions.first(where: { $0.sessionId == "s1" })?.mode, "away")
        XCTAssertEqual(confirmedSession.sessions.first(where: { $0.sessionId == "s1" })?.note, "keep shipping")

        let clearedSession = try await runWithClock(h) {
            try await service.setSessionAway(macId: h.mac.macId, sessionId: "s1", setting: .follow, note: nil, timeout: 10)
        }
        XCTAssertTrue(clearedSession.sessions.isEmpty)
        XCTAssertFalse(h.phone.isConnected)
    }

    // MARK: 7. Direct-mode peer background command lease

    func testDirectPeerBackgroundLeaseSendsForegroundFalseAndDisconnectsOnRelease() async throws {
        let h = Harness()
        let directMacId = Bytes.newId()
        let caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        let m2p = Bytes.random(32)
        let p2m = Bytes.random(32)
        let record = PairingRecord(
            macId: directMacId,
            macName: "Direct Studio",
            phoneId: h.phoneId,
            kid: Wire.kidPair,
            m2p: m2p,
            p2m: p2m,
            pairedAt: h.clock.now(),
            caps: caps,
            direct: DirectEndpoint(port: 45210, fixedHost: "direct.example.invalid", hosts: ["fd00::1"], relayUrl: "")
        )
        try h.vault.savePairing(record)
        await h.engine.start()
        // Keep engine backgrounded with zero broker settings.
        await h.engine.setForeground(false)

        let browser = DummyDirectBrowser()
        let (phoneStream, macStream) = MemoryStream.pair()
        let macSocket = DirectSocket(connection: macStream, readTimeout: 4)
        addTeardownBlock { macSocket.close() }

        let dialCount = AttemptCounter()
        await h.engine.installTestDirect(browser: browser) { targets in
            guard dialCount.next() == 1, let first = targets.first else { return nil }
            return (DirectSocket(connection: phoneStream), first)
        }

        let upTopic = Wire.topicUp(user: Wire.directUser, macId: directMacId)
        let downTopic = Wire.topicDown(user: Wire.directUser, phoneId: h.phoneId)

        let macResponder = Task { () -> (Bool?, AwaySet?, Bool) in
            func receiveNext() async throws -> Plain {
                let frame = try AHEnvelope.parseFrame(await macSocket.receive())
                guard case .message(let plain) = try AHEnvelope.openMessage(key: p2m, scope: .topic(upTopic), frame: frame) else {
                    throw BackendError.invalid("expected message")
                }
                return plain
            }
            func sendNext<M: WireMessage>(_ body: M) async throws {
                let frame = try Plain(body, nowMs: h.clock.nowMs()).sealed(
                    key: m2p, scope: .topic(downTopic), sender: directMacId, kid: Wire.kidPair
                )
                try await macSocket.send(frame, priority: .high)
            }

            let helloPlain = try await receiveNext()
            let hello = try helloPlain.body(as: Hello.self)
            try await sendNext(HelloAck(
                nonce: hello.nonce, epoch: "direct-ep-1", macName: "Direct Studio",
                caps: caps, slot: SlotInfo(active: true, autoActivation: false)
            ))
            try await sendNext(InboxSnapshot(epoch: "direct-ep-1", rev: 1, items: []))
            try await sendNext(AwayState(rev: 1, global: nil, sessions: [], escalatedWaiting: 0, muteAll: false))

            var receivedSet: AwaySet?
            var sawResync = false
            while !Task.isCancelled {
                let msg = try await receiveNext()
                if msg.t == AwaySet.type {
                    receivedSet = try msg.body(as: AwaySet.self)
                } else if msg.t == Wire.T.resync, (try? msg.body(as: Resync.self).stream) == "away" {
                    sawResync = true
                    let global = receivedSet?.on == true ? AwayGlobal(sinceMs: h.clock.nowMs(), note: receivedSet?.note, replies: 0) : nil
                    try await sendNext(AwayState(rev: 2, global: global, sessions: [], escalatedWaiting: 0, muteAll: false))
                    break
                }
            }
            return (hello.foreground, receivedSet, sawResync)
        }

        let service = makeService(h)
        let report = try await runWithClock(h) {
            try await service.setAwayMode(action: .on, note: "direct focus", targetMacIds: [directMacId], timeout: 10)
        }
        let (helloForeground, sentSet, sawResync) = try await macResponder.value

        XCTAssertEqual(helloForeground, false, "direct peer background lease must send hello.foreground == false")
        XCTAssertEqual(sentSet?.on, true)
        XCTAssertEqual(sentSet?.note, "direct focus")
        XCTAssertNil(sentSet?.muteAll)
        XCTAssertTrue(sawResync)
        XCTAssertEqual(report.applied.first?.status, .applied(.away))
        XCTAssertFalse(h.phone.isConnected, "direct-only lease never connects to MQTT broker")
        let directSocketsAfterRelease = await h.engine.directSockets.isEmpty
        XCTAssertTrue(directSocketsAfterRelease, "direct peer disconnects cleanly after final background lease release")
    }

    // MARK: 8. Regression tests for audit findings

    func testWaitForReadinessDoesNotResetDirectBackoffOrBrokerRefusedAndRetriesFailedPresence() async throws {
        // 1) Offline Direct Mac enters `.backoff` on first failed dial and terminates immediately without re-dialing.
        do {
            let h = Harness()
            let directMacId = Bytes.newId()
            let record = PairingRecord(
                macId: directMacId,
                macName: "Offline Direct",
                phoneId: h.phoneId,
                kid: Wire.kidPair,
                m2p: Bytes.random(32),
                p2m: Bytes.random(32),
                pairedAt: h.clock.now(),
                caps: Caps(newTask: false, interject: false, watch: false, away: true, binary: true),
                direct: DirectEndpoint(port: 45210, fixedHost: "offline.example.invalid", hosts: ["fd00::9"], relayUrl: "")
            )
            try h.vault.savePairing(record)
            await h.engine.start()
            await h.engine.setForeground(false)

            let browser = DummyDirectBrowser()
            let dialCount = AttemptCounter()
            await h.engine.installTestDirect(browser: browser) { _ in
                _ = dialCount.next()
                return nil
            }

            let snap = try await runWithClock(h, step: 0.05) {
                try await h.engine.withBackgroundLease(macIds: [directMacId], readiness: .away, timeout: 10) { $0 }
            }
            XCTAssertFalse(snap.timedOut, "failed direct dial settles via .backoff without waiting full timeout")
            XCTAssertTrue(snap.readyMacIds.isEmpty)
            XCTAssertEqual(snap.unreachableMacIds, [directMacId])
            XCTAssertEqual(dialCount.value, 1, "waitForReadiness must never reset direct backoff in its 50ms loop")
        }

        // 2) Broker auth refusal terminates immediately without resetting `.refused` in the wait loop.
        do {
            let h = Harness()
            h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
            await h.pair()
            await h.engine.setForeground(false)
            // Corrupt broker password so reconnect gets `.refused`.
            var badBroker = try XCTUnwrap(h.vault.broker)
            badBroker.password = "wrong-password"
            h.vault.broker = badBroker
            await h.engine.setBadBrokerPasswordForTest("wrong-password")
            let attemptsBefore = h.phone.attempts.count

            let snap = try await runWithClock(h, step: 0.05) {
                try await h.engine.withBackgroundLease(macIds: [h.mac.macId], readiness: .away, timeout: 10) { $0 }
            }
            XCTAssertFalse(snap.timedOut, "broker auth refusal must terminate readiness wait immediately")
            XCTAssertEqual(snap.unreachableMacIds, [h.mac.macId])
            XCTAssertEqual(h.phone.attempts.count - attemptsBefore, 1, "must not re-dial broker on .refused")
        }

        // 3) Failed `publishBackgroundPresence` keeps flag false and retries once broker accepts publishes again.
        do {
            let h = Harness()
            h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
            await h.pair()
            await h.engine.setForeground(false)
            let failsOnce = AttemptCounter()
            h.phone.beforePublish = { [phone = h.phone] topic in
                if topic.contains("/presence/"), failsOnce.next() == 1 {
                    phone.failsPublishes = true
                } else {
                    phone.failsPublishes = false
                }
            }
            let snap = try await runWithClock(h, step: 0.05) {
                try await h.engine.withBackgroundLease(macIds: [h.mac.macId], readiness: .away, timeout: 10) { snap in
                    let presence = h.presence(of: h.phoneId)
                    return (snap, presence)
                }
            }
            h.phone.beforePublish = nil
            XCTAssertEqual(snap.0.readyMacIds, [h.mac.macId])
            XCTAssertEqual(snap.1?.o, 1)
            XCTAssertEqual(snap.1?.fg, 0, "retried background presence succeeded after transient publish failure")
        }
    }

    func testFocusFilterReentryProtectsManualOverridePreservesOfflineOwnershipAndResetsPriorAlwaysRestore() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        h.mac.answersAway = false
        h.mac.preservePauseOnAwayOnly = true
        h.mac.skipAwayRevBumpOnNoOp = true
        await h.pair()
        await h.engine.setForeground(false)

        let service = makeService(h)

        // 1) Manual Pause during Focus A must NOT be overwritten when Focus B activates with `.away`.
        let onA = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "focus-a"), timeout: 10
            )
        }
        XCTAssertEqual(onA.changedMacIds, [h.mac.macId])
        XCTAssertEqual(h.mac.awayGlobal?.note, "focus-a")

        // User manually escalates Mac to Pause.
        h.mac.muteAll = true
        h.mac.awayGlobal = nil
        h.mac.awayRev += 1

        // Switching directly to Focus B (`away`) must see manual override and leave Pause intact.
        let switchB = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "focus-b"), timeout: 10
            )
        }
        XCTAssertTrue(switchB.changedMacIds.isEmpty)
        XCTAssertEqual(switchB.skippedManualMacIds, [h.mac.macId])
        XCTAssertEqual(h.mac.muteAll, true, "manual Pause must never be overwritten on Focus re-entry/switch")

        // Reset Mac back to Normal and clear state for next check.
        _ = try await runWithClock(h) { try await service.applyFocusFilter(FocusFilterRequest(), timeout: 10) }
        h.mac.muteAll = false
        h.mac.awayGlobal = nil
        h.mac.awayRev += 1

        // 2) Transient offline re-entry must preserve Focus ownership so Focus exit still restores.
        _ = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "travel"), timeout: 10
            )
        }
        XCTAssertNotNil(h.store.focusFilterState()?.appliedDevices[h.mac.macId])

        await h.mac.publishPresence(online: false)
        let reentryOffline = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "travel"), timeout: 10
            )
        }
        XCTAssertEqual(reentryOffline.unreachableMacIds, [h.mac.macId])
        XCTAssertNotNil(
            h.store.focusFilterState()?.appliedDevices[h.mac.macId],
            "transient offline re-entry must keep prior Focus ownership"
        )

        // Mac returns online -> Focus OFF reverts it cleanly.
        await h.mac.publishPresence(online: true)
        let restoredAfterOnline = try await runWithClock(h) {
            try await service.applyFocusFilter(FocusFilterRequest(), timeout: 10)
        }
        XCTAssertEqual(restoredAfterOnline.changedMacIds, [h.mac.macId])
        XCTAssertNil(h.mac.awayGlobal)

        // 3) Focus A (`alwaysRestoreNormal = true` with empty `appliedDevices`) -> Focus B (`.unchanged`, `urgent = .off`)
        //    must still reset Focus A's targeted Mac back to Normal!
        try h.vault.setUrgentNotifications(true)
        h.mac.awayGlobal = AwayGlobal(sinceMs: 1_000, note: "manual-before-a")
        h.mac.awayRev += 1
        _ = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .away, note: "sleep", alwaysReturnToNormalOnExit: true), timeout: 10
            )
        }
        XCTAssertTrue(h.store.focusFilterState()?.appliedDevices.isEmpty == true)
        XCTAssertEqual(h.store.focusFilterState()?.alwaysRestoreNormal, true)

        let directSwitch = try await runWithClock(h) {
            try await service.applyFocusFilter(
                FocusFilterRequest(computerMode: .unchanged, urgentNotifications: .off, alwaysReturnToNormalOnExit: false),
                timeout: 10
            )
        }
        XCTAssertEqual(directSwitch.changedMacIds, [h.mac.macId])
        XCTAssertNil(h.mac.awayGlobal, "switching directly out of alwaysRestoreNormal Focus must reset prior target to Normal")
        XCTAssertEqual(directSwitch.urgentNotificationsChangedTo, false)

        // 4) Network/timeout failure during smart restore reports `unreachableMacIds`, NOT `skippedManualMacIds`.
        _ = try await runWithClock(h) {
            try await service.applyFocusFilter(FocusFilterRequest(computerMode: .away, note: "focus-fail"), timeout: 10)
        }
        // Drop `Resync("away")` during Focus exit so `smartRestoreDevice` fails with timeout after readiness succeeds.
        h.mac.ignoreAwayResync = true
        let failedExit = try await runWithClock(h, step: 0.25) {
            try await service.applyFocusFilter(FocusFilterRequest(), timeout: 2.5)
        }
        h.mac.ignoreAwayResync = false
        XCTAssertEqual(failedExit.unreachableMacIds, [h.mac.macId])
        XCTAssertTrue(failedExit.skippedManualMacIds.isEmpty, "network failure must not be reported as manual skip")
    }

    func testMacRestartNewEpochFailsInFlightAwayConfirm() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        h.mac.answersAway = false
        h.mac.ignoreAwayResync = true
        await h.pair()
        await eventually("initial away") { await h.state().macs.first?.away != nil }

        // Start confirmed away write; `Resync("away")` is dropped so PhoneEngine stays armed in `nextAwayConfirm`.
        let confirmTask = Task {
            try await h.engine.setAwayConfirmed(macId: h.mac.macId, on: true, note: "old-epoch", muteAll: nil, timeout: 6)
        }
        await eventually("resync sent for old epoch") { h.mac.count(Resync.type) >= 1 }

        // Simulate same-address Mac restart (new epoch, no o: 0 offline transition) whose hello sync emits `AwayState(rev: 1)`.
        h.mac.ignoreAwayResync = false
        h.mac.epoch = "epoch-restarted"
        h.mac.awayGlobal = nil
        h.mac.awayRev = 1
        await h.mac.publishPresence(online: true)

        do {
            _ = try await confirmTask.value
            XCTFail("expected old-epoch confirmation to fail with macOffline on new epoch hello.ack")
        } catch let error as BackendError {
            XCTAssertEqual(error, .macOffline)
        }
        // Confirm the new epoch still synced cleanly afterwards.
        await eventually("restarted epoch synced") {
            let mac = await h.state().macs.first
            return mac?.away?.global == nil && mac?.link == .online
        }
    }

    func testAcknowledgeAllNotesKeepsPostSubmitSettleWindowWhenReadinessConsumesTimeout() async throws {
        let h = Harness()
        h.mac.caps = Caps(
            newTask: false, interject: false, watch: false, away: true, binary: true, notes: true, batchNoteAck: true
        )
        h.mac.autoAckNoteBatches = true
        await h.pair()
        await h.mac.deliver(makeNote(id: "note-tight"))
        await eventually("note synced") { await h.state().inbox.count == 1 }
        await h.engine.setForeground(false)

        // Hold hello snapshots briefly so readiness uses up almost the entire small timeout before submitting.
        h.mac.holdSnapshots = true
        let releaser = Task {
            try? await Task.sleep(nanoseconds: 40_000_000)
            h.mac.holdSnapshots = false
            await h.mac.sendSnapshots(to: h.phoneId)
        }

        let service = makeService(h)
        let report = try await runWithClock(h, step: 0.05) {
            try await service.acknowledgeAllNotes(targetMacIds: [h.mac.macId], timeout: 1.5)
        }
        _ = await releaser.value

        XCTAssertEqual(report.acknowledgedCount, 1, "post-submit settle window must allow NoteAckBatchAck to land")
        XCTAssertEqual(report.failedCount, 0)
        XCTAssertTrue(h.store.outboxItems().isEmpty, "must not leave unacknowledged NoteAckBatch in outbox")
    }

    func testComputerStatusExcludesOfflineStaleDataAndSetComputerModeSendsExplicitMuteAll() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, away: true, binary: true)
        h.mac.muteAll = false
        h.mac.awayGlobal = AwayGlobal(sinceMs: 1_000, note: "stale away", replies: 7)
        h.mac.awayEscalated = 3
        h.mac.answersAway = false
        await h.pair()
        await h.mac.deliver(sampleAsk(id: "stale-q"))
        await eventually("synced") {
            let s = await h.state()
            return s.inbox.count == 1 && s.macs.first?.away != nil
        }

        // Check `SetComputerModeIntent` passes explicit `muteAll == false` when setting `.normal` or `.away`.
        await h.engine.setForeground(false)
        let service = makeService(h)
        _ = try await runWithClock(h) {
            try await service.setComputerMode(mode: .normal, targetMacIds: [h.mac.macId], timeout: 10)
        }
        let lastSet = try XCTUnwrap(h.mac.received(AwaySet.type).last?.body(as: AwaySet.self))
        XCTAssertEqual(lastSet.muteAll, false, "SetComputerModeIntent must send explicit muteAll: false when capable")

        // Now set Mac Away again and take it offline: offline device must NOT pollute ComputerStatusSummary.
        h.mac.awayGlobal = AwayGlobal(sinceMs: 2_000, note: "offline-away", replies: 5)
        h.mac.awayRev += 1
        await h.mac.publishPresence(online: false)

        let summary = try await runWithClock(h) { try await service.computerStatus(timeout: 10) }
        XCTAssertFalse(summary.isOnline)
        XCTAssertEqual(summary.mode, .normal)
        XCTAssertNil(summary.awayNote)
        XCTAssertEqual(summary.autoRepliesCount, 0)
        XCTAssertEqual(summary.pendingQuestionsCount, 0)
        XCTAssertEqual(summary.escalatedWaitingCount, 0)
        XCTAssertEqual(summary.workingAgentsCount, 0)
    }

    func testTodoItemsBatchLookupUsesSingleBackgroundLease() async throws {
        let h = Harness()
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, todos: true, away: false, binary: true)
        h.mac.todoProjectsReply = TodoProjects(
            rev: 1, mode: "local",
            projects: [
                TodoProjectRow(id: "p1", name: "Proj One", pending: 1, scope: "local"),
                TodoProjectRow(id: "p2", name: "Proj Two", pending: 1, scope: "local"),
            ]
        )
        h.mac.todoLists["p1"] = ProjectTodos(id: "p1", rev: 1, name: "Proj One", pending: [TodoItem(id: "t1", text: "First")])
        h.mac.todoLists["p2"] = ProjectTodos(id: "p2", rev: 1, name: "Proj Two", pending: [TodoItem(id: "t2", text: "Second")])
        await h.pair()
        await h.engine.setForeground(false)

        let service = makeService(h)
        let id1 = TodoItemSnapshot.entityId(projectEntityId: CachedTodoProject.macKey(macId: h.mac.macId, projectId: "p1"), todoId: "t1")
        let id2 = TodoItemSnapshot.entityId(projectEntityId: CachedTodoProject.macKey(macId: h.mac.macId, projectId: "p2"), todoId: "t2")
        let attemptsBefore = h.phone.attempts.count

        let resolved = try await runWithClock(h) {
            await service.todoItems(identifiers: [id1, id2], timeout: 10)
        }
        XCTAssertEqual(Set(resolved.map(\.todoId)), ["t1", "t2"])
        XCTAssertEqual(h.phone.attempts.count - attemptsBefore, 1, "batch todo lookup must share one background lease")
        XCTAssertFalse(h.phone.isConnected)
    }
}

private struct DummyDirectBrowser: DirectEndpointBrowsing {
    let updates = AsyncStream<[String: NWEndpoint]>.makeStream()
    func results() -> AsyncStream<[String: NWEndpoint]> { updates.stream }
}

private extension PhoneEngine {
    func installTestDirect(
        browser: DummyDirectBrowser,
        dial: @escaping @Sendable ([DirectDialTarget]) async -> DirectDialResult?
    ) {
        directBrowser = browser
        dialDirect = dial
    }

    func setBadBrokerPasswordForTest(_ password: String) {
        settings?.password = password
    }
}

private actor UrgentRecorder {
    private(set) var values: [Bool] = []
    func record(_ value: Bool) { values.append(value) }
}

private final class AttemptCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func next() -> Int {
        lock.withLock {
            count += 1
            return count
        }
    }
}
