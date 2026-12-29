import XCTest
@testable import AHProtocol
@testable import AHStore

final class IntentStoreTests: XCTestCase {
    private func makeStore() -> (LocalStore, URL) {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("ah-intent-store-\(UUID().uuidString)", isDirectory: true)
        return (LocalStore(root: dir), dir)
    }

    func testCachedTodoProjectsPersistDeduplicateAndCleanUpOnForget() {
        let (store, dir) = makeStore()
        defer { try? FileManager.default.removeItem(at: dir) }

        let macAReply = TodoProjects(
            rev: 1, mode: "icloud",
            projects: [
                TodoProjectRow(id: "p1", name: "Alpha", hint: "work", repo: "example.invalid/org/alpha", pending: 3, scope: "synced"),
                TodoProjectRow(id: "p2", name: "LocalA", pending: 1, scope: "localOnly"),
            ]
        )
        store.mergeTodoProjects(macAReply, macId: "mac-a", macName: "Mac A")

        let macBReply = TodoProjects(
            rev: 1, mode: "local",
            projects: [
                TodoProjectRow(id: "p3", name: "LocalB", pending: 2, scope: "local"),
                TodoProjectRow(id: "p4", name: "CloudGhost", pending: 5, scope: "cloudOnly"),
            ]
        )
        store.mergeTodoProjects(macBReply, macId: "mac-b", macName: "Mac B")

        // Reload from a fresh LocalStore instance to verify disk persistence.
        let reloaded = LocalStore(root: dir)
        let items = reloaded.cachedTodoProjects()
        XCTAssertEqual(items.map(\.name), ["Alpha", "LocalB", "LocalA"])
        XCTAssertEqual(items[0].id, CachedTodoProject.icloudKey(repo: "example.invalid/org/alpha"))
        XCTAssertEqual(items[0].icloudRepo, "example.invalid/org/alpha")
        XCTAssertFalse(items.contains(where: { $0.name == "CloudGhost" }))

        // Forgetting mac-a drops all entries anchored to mac-a (including iCloud entries referencing its macId/projectId).
        reloaded.forget(macId: "mac-a")
        let afterForgetA = LocalStore(root: dir).cachedTodoProjects()
        XCTAssertEqual(afterForgetA.map(\.name), ["LocalB"])

        // Forgetting the last remaining Mac leaves the cache completely empty on disk.
        reloaded.forget(macId: "mac-b")
        XCTAssertTrue(LocalStore(root: dir).cachedTodoProjects().isEmpty)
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
}
