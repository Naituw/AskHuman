import XCTest
@testable import AHProtocol
@testable import AHStore

final class IntentStoreTests: XCTestCase {
    private func makeStore() -> (LocalStore, URL) {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("ah-intent-store-\(UUID().uuidString)", isDirectory: true)
        return (LocalStore(root: dir), dir)
    }

    func testPerMacTodoProjectSnapshotsPreserveCanonicalRankingMetadataAndCleanUpOnForget() {
        let (store, dir) = makeStore()
        defer { try? FileManager.default.removeItem(at: dir) }

        // Canonical ranking puts a history-only active project ("Zeta") ahead of an alphabetically
        // earlier empty worktree ("Alpha-wt") and keeps all row metadata intact.
        let macAReply = TodoProjects(
            rev: 3, mode: "icloud",
            projects: [
                TodoProjectRow(
                    id: "p-zeta", name: "Zeta", hint: "main", repo: "example.invalid/org/zeta",
                    pending: 0, history: 14, scope: "synced", section: "synced", macs: ["Mac A", "Mac B"]
                ),
                TodoProjectRow(
                    id: "p-local-a", name: "LocalOnlyA", pending: 2, history: 5,
                    scope: "localOnly", section: "localOnly"
                ),
                TodoProjectRow(
                    id: "p-wt", name: "Alpha-wt", pending: 0, history: 0,
                    scope: "localOnly", section: "empty"
                ),
            ]
        )
        store.saveTodoProjectSnapshot(macAReply, macId: "mac-a", macName: "Mac A")

        // Verify per-Mac storage does not enforce a global 200-item cap across multiple Macs.
        let macBRows = (0..<150).map { i in
            TodoProjectRow(id: "b-\(i)", name: "ProjB-\(i)", pending: 0, history: 1, scope: "local", section: "withTodos")
        }
        let macBReply = TodoProjects(rev: 1, mode: "local", projects: macBRows)
        store.saveTodoProjectSnapshot(macBReply, macId: "mac-b", macName: "Mac B")

        let macCRows = (0..<150).map { i in
            TodoProjectRow(id: "c-\(i)", name: "ProjC-\(i)", pending: 0, history: 1, scope: "local", section: "withTodos")
        }
        store.saveTodoProjectSnapshot(TodoProjects(rev: 1, mode: "local", projects: macCRows), macId: "mac-c", macName: "Mac C")

        // Reload from a fresh LocalStore instance to verify atomic disk persistence.
        let reloaded = LocalStore(root: dir)
        let snapshots = reloaded.todoProjectSnapshots()
        XCTAssertEqual(Set(snapshots.keys), ["mac-a", "mac-b", "mac-c"])

        let snapA = try! XCTUnwrap(snapshots["mac-a"])
        XCTAssertEqual(snapA.projects.projects.map(\.id), ["p-zeta", "p-local-a", "p-wt"], "canonical Mac order preserved")
        XCTAssertEqual(snapA.projects.projects[0].history, 14)
        XCTAssertEqual(snapA.projects.projects[0].section, "synced")
        XCTAssertEqual(snapA.projects.projects[0].macs, ["Mac A", "Mac B"])
        XCTAssertEqual(snapA.projects.projects[2].section, "empty")

        // Combined across Macs exceeds 200 without dropping entries.
        let totalCachedRows = snapshots.values.reduce(0) { $0 + $1.projects.projects.count }
        XCTAssertEqual(totalCachedRows, 303)

        // Atomic replacement removes deleted/un-synced repos from mac-a immediately.
        let updatedMacA = TodoProjects(
            rev: 4, mode: "local",
            projects: [TodoProjectRow(id: "p-local-a", name: "LocalOnlyA", pending: 2, history: 5, scope: "local", section: "withTodos")]
        )
        reloaded.saveTodoProjectSnapshot(updatedMacA, macId: "mac-a", macName: "Mac A")
        XCTAssertEqual(LocalStore(root: dir).todoProjectSnapshot(macId: "mac-a")?.projects.projects.map(\.id), ["p-local-a"])

        // Forgetting a Mac removes its snapshot cleanly on disk while keeping other Macs intact.
        reloaded.forget(macId: "mac-a")
        XCTAssertNil(LocalStore(root: dir).todoProjectSnapshot(macId: "mac-a"))
        XCTAssertEqual(Set(LocalStore(root: dir).todoProjectSnapshots().keys), ["mac-b", "mac-c"])

        reloaded.forget(macId: "mac-b")
        reloaded.forget(macId: "mac-c")
        XCTAssertTrue(LocalStore(root: dir).todoProjectSnapshots().isEmpty)
    }

    func testFocusFilterStatePersistsAndCleansUpForgottenDevice() {
        let (store, dir) = makeStore()
        defer { try? FileManager.default.removeItem(at: dir) }

        let state = FocusFilterState(
            appliedDevices: [
                "mac-a": FocusAppliedDevice(macId: "mac-a", appliedMode: "away", previousMode: "normal", appliedNote: "focus"),
                "mac-b": FocusAppliedDevice(macId: "mac-b", appliedMode: "paused", previousMode: "normal"),
            ],
            urgentNotificationsOverride: FocusUrgentOverride(previousValue: true, appliedValue: false),
            alwaysRestoreNormal: true,
            targetMacIds: ["mac-a", "mac-b"]
        )
        XCTAssertTrue(store.saveFocusFilterState(state))

        let reloaded = LocalStore(root: dir)
        XCTAssertEqual(reloaded.focusFilterState(), state)

        reloaded.forget(macId: "mac-a")
        let updated = LocalStore(root: dir).focusFilterState()
        XCTAssertEqual(updated.map { Array($0.appliedDevices.keys) }, ["mac-b"])
        XCTAssertEqual(updated?.targetMacIds, ["mac-b"])
        XCTAssertEqual(updated?.alwaysRestoreNormal, true)

        // Forgetting the last explicitly targeted Mac must clear `alwaysRestoreNormal` so exit never widens to all Macs.
        reloaded.forget(macId: "mac-b")
        let afterLastTarget = LocalStore(root: dir).focusFilterState()
        XCTAssertNil(afterLastTarget?.targetMacIds)
        XCTAssertEqual(afterLastTarget?.alwaysRestoreNormal, false)
        XCTAssertEqual(afterLastTarget?.urgentNotificationsOverride, FocusUrgentOverride(previousValue: true, appliedValue: false))

        // When no urgent override remains either, forgetting the sole explicitly targeted Mac clears Focus state completely.
        let singleTargetOnly = FocusFilterState(
            appliedDevices: [:],
            urgentNotificationsOverride: nil,
            alwaysRestoreNormal: true,
            targetMacIds: ["mac-only"]
        )
        XCTAssertTrue(reloaded.saveFocusFilterState(singleTargetOnly))
        reloaded.forget(macId: "mac-only")
        XCTAssertNil(LocalStore(root: dir).focusFilterState())

        reloaded.saveFocusFilterState(nil)
        XCTAssertNil(LocalStore(root: dir).focusFilterState())
    }

    func testLegacyTodoCacheCleanupAndCorruptSnapshotRemovalOnForget() throws {
        let (_, dir) = makeStore()
        defer { try? FileManager.default.removeItem(at: dir) }

        let fm = FileManager.default
        let legacyURL = dir.appendingPathComponent("todo-projects-cache.json")
        let todoDir = dir.appendingPathComponent("todo-projects", isDirectory: true)
        try fm.createDirectory(at: todoDir, withIntermediateDirectories: true)
        let corruptURL = todoDir.appendingPathComponent(Bytes.b64u(Data("mac-corrupt".utf8)) + ".json")

        try Data("{\"legacy\":true}".utf8).write(to: legacyURL)
        try Data("{not valid json".utf8).write(to: corruptURL)
        XCTAssertTrue(fm.fileExists(atPath: legacyURL.path))
        XCTAssertTrue(fm.fileExists(atPath: corruptURL.path))

        // First read of per-Mac snapshots cleans up the retired flat cache file.
        let reader = LocalStore(root: dir)
        XCTAssertTrue(reader.todoProjectSnapshots().isEmpty)
        XCTAssertFalse(fm.fileExists(atPath: legacyURL.path), "legacy flat todo cache must be removed")
        XCTAssertTrue(fm.fileExists(atPath: corruptURL.path), "unreadable snapshot still sits on disk until forget")

        // Forgetting a Mac also cleans any legacy cache file and unconditionally deletes a corrupt snapshot file.
        try Data("{\"legacy\":true}".utf8).write(to: legacyURL)
        let forgetter = LocalStore(root: dir)
        forgetter.forget(macId: "mac-corrupt")
        XCTAssertFalse(fm.fileExists(atPath: legacyURL.path), "forget must also remove legacy todo cache")
        XCTAssertFalse(fm.fileExists(atPath: corruptURL.path), "forget must purge corrupt snapshot files on disk")
    }
}
