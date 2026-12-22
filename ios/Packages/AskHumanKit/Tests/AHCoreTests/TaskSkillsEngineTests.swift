import XCTest
@testable import AHCore
import AHProtocol

final class TaskSkillsEngineTests: XCTestCase {
    func testFetchUsesFreshIdsAndIgnoresAStaleWorkspaceExpiry() async throws {
        let h = Harness()
        h.mac.caps.taskSkills = true
        await h.pair()
        let key = TaskSkillsKey(macId: h.mac.macId, workspaceId: "ws1", agentKind: "codex")

        await h.engine.loadTaskSkills(macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind)
        await h.engine.loadTaskSkills(macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind, forceReload: true)
        await eventually("both catalog requests") { h.mac.count(TaskSkillsGet.type) == 2 }
        let requests = try h.mac.received(TaskSkillsGet.type).map { try $0.body(as: TaskSkillsGet.self) }
        XCTAssertEqual(requests.map(\.workspaceId), ["ws1", "ws1"])
        XCTAssertEqual(requests.map(\.agentKind), ["codex", "codex"])
        XCTAssertNil(requests[0].forceReload)
        XCTAssertEqual(requests[1].forceReload, true)
        XCTAssertNotEqual(requests[0].reqId, requests[1].reqId)
        let loading = await h.state().taskSkills[key]
        XCTAssertEqual(loading, .loading)

        await h.mac.sendDown(reply(to: requests[0], status: "workspaceExpired"), to: h.phoneId)
        let current = reply(to: requests[1])
        await h.mac.sendDown(current, to: h.phoneId)
        await eventually("only the current catalog is used") { await h.state().taskSkills[key] == .ready(current) }
        XCTAssertEqual(h.mac.count(TaskOptionsGet.type), 0)
    }

    func testCurrentWorkspaceExpiryRefreshesTaskOptions() async throws {
        let h = Harness()
        h.mac.caps.taskSkills = true
        await h.pair()
        let key = TaskSkillsKey(macId: h.mac.macId, workspaceId: "expired", agentKind: "codex")

        await h.engine.loadTaskSkills(macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind)
        await eventually("catalog request") { h.mac.count(TaskSkillsGet.type) == 1 }
        let request = try h.mac.received(TaskSkillsGet.type)[0].body(as: TaskSkillsGet.self)
        await h.mac.sendDown(reply(to: request, status: "workspaceExpired"), to: h.phoneId)
        await eventually("the Mac offers its current workspaces") {
            guard case .ready(let options) = await h.state().taskOptions[key.macId] else { return false }
            return options.workspaces == h.mac.taskOptions.workspaces
        }
        XCTAssertEqual(h.mac.count(TaskOptionsGet.type), 1)
        let state = await h.state().taskSkills[key]
        XCTAssertEqual(state, .failed("workspaceExpired"))
    }

    func testCatalogFailureAndTimeoutLeaveARetryableFetch() async throws {
        let h = Harness()
        h.mac.caps.taskSkills = true
        await h.pair()
        let key = TaskSkillsKey(macId: h.mac.macId, workspaceId: "ws1", agentKind: "codex")

        await h.engine.loadTaskSkills(macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind)
        await eventually("catalog request") { h.mac.count(TaskSkillsGet.type) == 1 }
        let request = try h.mac.received(TaskSkillsGet.type)[0].body(as: TaskSkillsGet.self)
        await h.mac.sendDown(reply(to: request, status: "failed"), to: h.phoneId)
        await eventually("catalog failure") { await h.state().taskSkills[key] == .failed("failed") }

        await h.engine.loadTaskSkills(macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind, forceReload: true)
        await h.advance(until: { await h.state().taskSkills[key] == .failed("timeout") }, "catalog timeout")
        XCTAssertEqual(h.mac.count(TaskOptionsGet.type), 0)
    }

    func testOlderMacGetsNoCatalogRequestOrTaskWithSkills() async throws {
        let h = Harness()
        await h.pair()
        await h.engine.loadTaskSkills(macId: h.mac.macId, workspaceId: "ws1", agentKind: "codex")
        let skills = await h.state().taskSkills
        XCTAssertTrue(skills.isEmpty)
        XCTAssertEqual(h.mac.count(TaskSkillsGet.type), 0)

        do {
            _ = try await h.engine.createTask(macId: h.mac.macId, draft: skillOnlyDraft())
            XCTFail("the Mac must support task skills")
        } catch let error as BackendError {
            XCTAssertEqual(error, .rejected("skillsUnsupported"))
        }
        XCTAssertEqual(h.mac.count(TaskCreate.type), 0)
    }

    func testSkillOnlyTaskRetainsItsIdAndSkillsAfterPublishFailure() async throws {
        let h = Harness()
        h.mac.caps.taskSkills = true
        await h.pair()
        h.phone.failsPublishes = true
        let draft = skillOnlyDraft()

        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(task.id, id)
        XCTAssertEqual(task.skills, draft.skills)
        XCTAssertTrue(task.canRetry)
        XCTAssertEqual(h.mac.count(TaskCreate.type), 0)

        h.phone.failsPublishes = false
        h.mac.ignoreTasks = true
        try await h.engine.retryTask(id: id)
        await eventually("the same task was sent") { h.mac.count(TaskCreate.type) == 1 }
        let create = try h.mac.received(TaskCreate.type)[0].body(as: TaskCreate.self)
        XCTAssertEqual(create.clientMsgId, id)
        XCTAssertEqual(create.text, "")
        XCTAssertEqual(create.skills, draft.skills)
        XCTAssertNil(create.files)
        XCTAssertEqual(h.mac.count(UploadBegin.type), 0)

        await h.advance(until: { await h.state().tasks.first?.canRetry == true }, "the accept timeout")
        try await h.engine.retryTask(id: id)
        await eventually("retransmitted task") { h.mac.count(TaskCreate.type) == 2 }
        XCTAssertEqual(try h.mac.received(TaskCreate.type)[1].body(as: TaskCreate.self), create)
    }

    private func reply(to request: TaskSkillsGet, status: String = "ok") -> TaskSkills {
        TaskSkills(reqId: request.reqId, workspaceId: request.workspaceId, agentKind: request.agentKind, status: status,
            deliveryMode: .nativeMulti, skills: status == "ok" ? [SkillOption(name: "review", scope: .user)] : [])
    }

    private func skillOnlyDraft() -> TaskDraft {
        TaskDraft(workspaceId: "ws1", workspaceName: "Project", agentKind: "codex", agentLabel: "Codex",
            permission: "default", skills: ["review", "ios-testflight"], text: "")
    }
}
