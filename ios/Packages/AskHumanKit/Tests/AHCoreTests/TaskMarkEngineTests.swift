import XCTest
@testable import AHCore
@testable import AHProtocol

/// The mark of a new task on the wire (docs/specs/session-marks.md D16).
final class TaskMarkEngineTests: XCTestCase {
    private func ready(_ h: Harness) async {
        await h.pair()
        await h.engine.loadTaskOptions(macId: h.mac.macId)
        await eventually("task options") {
            if case .ready? = await h.state().taskOptions[h.mac.macId] { return true }
            return false
        }
    }

    private func draft(mark: MarkView?) -> TaskDraft {
        TaskDraft(
            workspaceId: "ws1", workspaceName: "Project", agentKind: "claude", agentLabel: "Claude", permission: "default",
            mark: mark, text: "Write the release notes"
        )
    }

    private func rawBody(_ plain: Plain) -> [String: JSONValue] {
        guard case .object(let object) = plain.b else { return [:] }
        return object
    }

    func testTheMarkGoesOutWithTheTaskAndAResendCarriesTheSameOne() async throws {
        let h = Harness()
        h.mac.ignoreTasks = true
        await ready(h)
        let mark = MarkView(glyph: "R", color: "green", label: "发布")
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft(mark: mark))
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        let create = try h.mac.received(TaskCreate.type)[0].body(as: TaskCreate.self)
        XCTAssertEqual(create.mark, mark)
        XCTAssertEqual(
            rawBody(h.mac.received(TaskCreate.type)[0])["mark"],
            .object(["glyph": .string("R"), "color": .string("green"), "label": .string("发布")])
        )

        // The outcome was not heard: the same task goes out again, under the same id and with the same mark.
        await h.advance(until: { await h.state().tasks.first?.stage == "failed" }, "accept timeout")
        h.mac.ignoreTasks = false
        try await h.engine.retryTask(id: id)
        await eventually("retry") { h.mac.count(TaskCreate.type) == 2 }
        XCTAssertEqual(try h.mac.received(TaskCreate.type)[1].body(as: TaskCreate.self), create)
    }

    func testATaskWithoutAMarkSendsNoMarkAtAll() async throws {
        let h = Harness()
        await ready(h)
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft(mark: nil))
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        XCTAssertNil(rawBody(h.mac.received(TaskCreate.type)[0])["mark"], "what an older Mac knows how to read")
    }

    func testAMarkWithoutALabelOmitsTheLabel() async throws {
        let h = Harness()
        await ready(h)
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft(mark: MarkView(glyph: "i:rocket", color: "teal")))
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        XCTAssertEqual(
            rawBody(h.mac.received(TaskCreate.type)[0])["mark"], .object(["glyph": .string("i:rocket"), "color": .string("teal")])
        )
    }
}
