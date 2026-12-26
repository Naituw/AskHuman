import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// The model and the effort of a new task through the real engine and a fake Mac
/// (`docs/specs/ios-task-model.md`).
final class AgentModelTests: XCTestCase {
    private func offered() -> TaskOptions {
        TaskOptions(
            enabled: true, permissionMode: "ask",
            workspaces: [WorkspaceOption(id: "ws1", label: "HumanInLoop", subtitle: "~/Developer", pinned: true, lastUsedAt: 0)],
            agents: [
                AgentOption(
                    kind: "codex", label: "Codex", ready: true, subtitle: "Terminal", permissionSelectable: true,
                    models: [
                        ModelOption(id: "model-a", label: "Model A", note: "A note", efforts: ["low", "medium", "high"], defaultEffort: "medium"),
                        ModelOption(id: "model-b", label: "Model B"),
                    ],
                    defaultModel: DefaultModel(label: "Model A", efforts: ["low", "medium", "high"], defaultEffort: "high")
                ),
                AgentOption(kind: "claude", label: "Claude Code", ready: true, subtitle: "Terminal", permissionSelectable: true),
            ]
        )
    }

    private func draft(model: String? = nil, effort: String? = nil, label: String? = nil) -> TaskDraft {
        TaskDraft(
            workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "codex", agentLabel: "Codex", permission: "default",
            model: model, effort: effort, modelLabel: label, text: "Fix the build"
        )
    }

    private func loadInitialOptions(_ h: Harness) async throws -> TaskOptions {
        let id = h.mac.macId
        await h.pair()
        await h.engine.loadTaskOptions(macId: id)
        var initial: TaskOptions?
        await eventually("initial options") {
            guard case .ready(let options) = await h.state().taskOptions[id] else { return false }
            initial = options
            return true
        }
        return try XCTUnwrap(initial)
    }

    func testTheModelsOfTheMacArriveWithTheChoices() async throws {
        let h = Harness()
        h.mac.taskOptions = offered()
        let options = try await loadInitialOptions(h)
        let codex = try unwrap(options.agents.first { $0.kind == "codex" })
        XCTAssertEqual(codex.models?.map(\.id), ["model-a", "model-b"])
        XCTAssertEqual(codex.models?.first?.efforts, ["low", "medium", "high"])
        XCTAssertEqual(codex.models?.first?.defaultEffort, "medium")
        XCTAssertEqual(codex.defaultModel?.label, "Model A")
        XCTAssertEqual(codex.defaultModel?.defaultEffort, "high")
        XCTAssertNil(options.agents.first { $0.kind == "claude" }?.models, "an Agent the Mac lists no models for has none")
    }

    func testModelRefreshKeepsReadyOptionsUntilReplyAndThroughTimeout() async throws {
        let h = Harness()
        let id = h.mac.macId
        var options = offered()
        options.agents[0].kind = "antigravity"
        h.mac.taskOptions = options
        let initial = try await loadInitialOptions(h)

        h.mac.ignoreTaskOptions = true
        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "antigravity")
        await eventually("refresh request") { h.mac.count(TaskOptionsGet.type) == 2 }
        let request = try h.mac.received(TaskOptionsGet.type)[1].body(as: TaskOptionsGet.self)
        let reqId = try XCTUnwrap(request.reqId)
        XCTAssertEqual(request, TaskOptionsGet(reqId: reqId, forceReload: true, agentKind: "antigravity"))
        let refreshing = await h.state()
        XCTAssertTrue(refreshing.refreshingTaskOptions.contains(id))
        XCTAssertEqual(refreshing.taskOptions[id], .ready(initial))

        options.reqId = reqId
        options.agents[0].models = [ModelOption(id: "new", label: "New")]
        let updated = options
        await h.mac.sendDown(updated, to: h.phoneId)
        await eventually("updated models") {
            let state = await h.state()
            return state.taskOptions[id] == .ready(updated) && !state.refreshingTaskOptions.contains(id)
        }

        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "antigravity")
        XCTAssertEqual(PhoneEngine.taskOptionsRefreshTimeout, 25)
        await h.pass(seconds: 24)
        let pending = await h.state()
        XCTAssertTrue(pending.refreshingTaskOptions.contains(id))
        await h.advance(until: { !(await h.state()).refreshingTaskOptions.contains(id) }, limit: 2, "refresh timeout")
        let timedOut = await h.state()
        XCTAssertEqual(timedOut.taskOptions[id], .ready(updated))
    }

    func testRefreshIgnoresAnOlderReplyAndTimeoutButAcceptsLegacyReplies() async throws {
        let h = Harness()
        let id = h.mac.macId
        let initial = try await loadInitialOptions(h)
        let oldId = try XCTUnwrap(initial.reqId)
        h.mac.ignoreTaskOptions = true
        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "antigravity")
        await eventually("both requests") { h.mac.count(TaskOptionsGet.type) == 2 }
        let requests = try h.mac.received(TaskOptionsGet.type).map { try $0.body(as: TaskOptionsGet.self) }
        XCTAssertEqual(requests[0], TaskOptionsGet(reqId: oldId))
        let currentId = try XCTUnwrap(requests[1].reqId)
        XCTAssertNotEqual(oldId, currentId)

        var reply = offered()
        reply.reqId = oldId
        await h.engine.onTaskOptions(id, reply)
        await h.engine.taskOptionsTimedOut(id, reqId: oldId)
        let pending = await h.state()
        XCTAssertTrue(pending.refreshingTaskOptions.contains(id))
        XCTAssertEqual(pending.taskOptions[id], .ready(initial))

        reply.reqId = currentId
        let current = reply
        await h.mac.sendDown(current, to: h.phoneId)
        await eventually("matching reply") {
            let state = await h.state()
            return state.taskOptions[id] == .ready(current) && !state.refreshingTaskOptions.contains(id)
        }

        // A superseded reply arriving after the newer request already completed must still be ignored.
        var lateOld = initial
        lateOld.reqId = oldId
        await h.engine.onTaskOptions(id, lateOld)
        let afterLate = await h.state()
        XCTAssertEqual(afterLate.taskOptions[id], .ready(current))

        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "codex")
        await h.mac.sendDown(h.mac.taskOptions, to: h.phoneId)
        await eventually("legacy reply") {
            let state = await h.state()
            return state.taskOptions[id] == .ready(h.mac.taskOptions) && !state.refreshingTaskOptions.contains(id)
        }
    }

    func testWorkspaceExpiredSkillsDoesNotCancelAnInFlightModelRefresh() async throws {
        let h = Harness()
        let id = h.mac.macId
        h.mac.caps.taskSkills = true
        let initial = try await loadInitialOptions(h)
        h.mac.ignoreTaskOptions = true

        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "antigravity")
        await eventually("refresh started") { await h.state().refreshingTaskOptions.contains(id) }
        let rawRefreshId = await h.engine.taskOptionsRequests[id]
        let refreshReqId = try XCTUnwrap(rawRefreshId)

        await h.engine.loadTaskSkills(macId: id, workspaceId: "w1", agentKind: "antigravity")
        await eventually("skills request") { h.mac.count(TaskSkillsGet.type) == 1 }
        let skillsReq = try h.mac.received(TaskSkillsGet.type)[0].body(as: TaskSkillsGet.self)
        await h.mac.sendDown(
            TaskSkills(
                reqId: skillsReq.reqId, workspaceId: "w1", agentKind: "antigravity",
                status: "workspaceExpired", deliveryMode: .nativeMulti, skills: []
            ),
            to: h.phoneId
        )
        await eventually("workspace expired") {
            let key = TaskSkillsKey(macId: id, workspaceId: "w1", agentKind: "antigravity")
            return await h.state().taskSkills[key] == .failed("workspaceExpired")
        }
        let during = await h.state()
        XCTAssertTrue(during.refreshingTaskOptions.contains(id))
        XCTAssertEqual(during.taskOptions[id], .ready(initial))
        let stillActive = await h.engine.taskOptionsRequests[id]
        XCTAssertEqual(stillActive, refreshReqId)
    }

    func testDisconnectFailsALoadingRetryImmediately() async throws {
        let h = Harness()
        let id = h.mac.macId
        await h.pair()
        h.mac.ignoreTaskOptions = true
        await h.engine.loadTaskOptions(macId: id)
        await h.advance(until: { await h.state().taskOptions[id] == .failed("timeout") }, "initial timeout")

        await h.engine.loadTaskOptions(macId: id, forceReload: true)
        let retry = await h.state()
        XCTAssertEqual(retry.taskOptions[id], .loading)
        await h.mac.publishPresence(online: false)
        await eventually("offline without advancing the clock") {
            await h.state().taskOptions[id] == .failed("offline")
        }
        let active = await h.engine.taskOptionsRequests[id]
        XCTAssertNil(active)
    }

    func testDisconnectEndsModelRefreshWithoutDiscardingOptions() async throws {
        let h = Harness()
        let id = h.mac.macId
        let initial = try await loadInitialOptions(h)
        h.mac.ignoreTaskOptions = true
        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "codex")
        await h.mac.publishPresence(online: false)
        await eventually("refresh stopped") { !(await h.state()).refreshingTaskOptions.contains(id) }
        await h.engine.loadTaskOptions(macId: id, forceReload: true, agentKind: "codex")
        let offline = await h.state()
        XCTAssertFalse(offline.refreshingTaskOptions.contains(id))
        XCTAssertEqual(offline.taskOptions[id], .ready(initial))
    }

    func testThePickTravelsInTheTaskAndStaysOnTheProgress() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil), ("launching", nil, nil)]
        await h.pair()
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft(model: "model-a", effort: "high", label: "Model A"))
        await eventually("launching") { await h.state().tasks.first?.stage == "launching" }

        let create = try h.mac.received(TaskCreate.type)[0].body(as: TaskCreate.self)
        XCTAssertEqual(create.clientMsgId, id)
        XCTAssertEqual(create.model, "model-a")
        XCTAssertEqual(create.effort, "high")
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(task.modelLabel, "Model A", "the progress page shows what was picked, by name")
        XCTAssertEqual(task.effort, "high")
        XCTAssertTrue(task.hasModelPick)
    }

    func testATaskWithoutAPickSendsNoModelKeysAndShowsNoPick() async throws {
        let h = Harness()
        await h.pair()
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft())
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        let plain = try h.mac.received(TaskCreate.type)[0]
        XCTAssertNil(plain.b["model"], "Default sends nothing, so an older Mac sees what it always saw")
        XCTAssertNil(plain.b["effort"])
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertFalse(task.hasModelPick)
    }

    func testAnEffortWithoutAModelIsSentAlone() async throws {
        let h = Harness()
        await h.pair()
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft(effort: "max"))
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        let plain = try h.mac.received(TaskCreate.type)[0]
        XCTAssertNil(plain.b["model"])
        XCTAssertEqual(plain.b["effort"], .string("max"))
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertNil(task.modelLabel)
        XCTAssertTrue(task.hasModelPick)
    }

    func testARefusalForTheModelIsKeptAsItCameAndIsFinal() async throws {
        for reason in ["modelUnavailable", "effortUnavailable"] {
            let h = Harness()
            h.mac.taskScript = [("accepted", nil, nil), ("failed", reason, nil)]
            await h.pair()
            _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft(model: "model-a", effort: "high", label: "Model A"))
            await eventually("failed") { await h.state().tasks.first?.stage == "failed" }
            let task = try unwrap(await h.state().tasks.first)
            XCTAssertEqual(task.reason, reason)
            XCTAssertFalse(task.canRetry, "the Mac said no: the form is sent again as a new task")
        }
    }

    func testARetryOfAPickedTaskSendsTheSamePickUnderTheSameId() async throws {
        let h = Harness()
        h.mac.ignoreTasks = true
        await h.pair()
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft(model: "model-b", effort: nil, label: "Model B"))
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        await h.advance(until: { await h.state().tasks.first?.stage == "failed" }, "the accept timeout")

        h.mac.ignoreTasks = false
        try await h.engine.retryTask(id: id)
        await eventually("launched") { await h.state().tasks.first?.stage == "launched" }
        let sent = try h.mac.received(TaskCreate.type).map { try $0.body(as: TaskCreate.self) }
        XCTAssertEqual(sent.map(\.clientMsgId), [id, id])
        XCTAssertEqual(sent.map(\.model), ["model-b", "model-b"], "the Mac matches a repeat by its content: it must not differ")
        XCTAssertEqual(sent.map(\.effort), [nil, nil])
    }

    // MARK: what the session runs with

    func testTheLiveFrameCarriesTheModelAndTheEffortWhenTheMacKnowsThem() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = AgentItem.key(h.mac.macId, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }
        var frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertNil(frame.model, "a Mac that does not say shows nothing")
        XCTAssertNil(frame.reasoning)

        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 2, text: "Second", model: "model-b", reasoning: "high")
        await eventually("the model") { await h.state().watches[id]?.frame?.model == "model-b" }
        frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.reasoning, "high")

        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 3, text: "Third", model: "model-b")
        await eventually("the third frame") { await h.state().watches[id]?.frame?.text == "Third" }
        frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.model, "model-b")
        XCTAssertNil(frame.reasoning)
    }

    func testAnEmptyModelInAFrameCountsAsNone() throws {
        let frame = try XCTUnwrap(WatchFrameData(json: .object(["phase": .string("working"), "model": .string(""), "reasoning": .int(3)])))
        XCTAssertNil(frame.model)
        XCTAssertNil(frame.reasoning, "a value that is not text is ignored, not an error")
    }
}
