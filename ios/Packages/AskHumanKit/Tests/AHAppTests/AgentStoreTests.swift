import XCTest
import Observation
import AHProtocol
import AHStore
import AHMock
@testable import AHCore

@MainActor
final class AgentStoreTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!

    private func make(latency: Double = 0, scenario: MockBackend.Scenario = .demo, defaults: UserDefaults? = nil) async {
        backend = MockBackend(scenario: scenario, latency: latency)
        let preferences = defaults ?? UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: preferences)
        await store.start()
        await eventually("first state") { self.store.state.foreground }
    }

    private var working: AgentItem { store.agent(id: AgentItem.key(MockData.homeMacId, MockData.workingAgentKey))! }

    // MARK: list

    func testAgentsAreGroupedByStateWithQuestionsFirst() async {
        await make()
        let sections = store.agentSections()
        XCTAssertEqual(sections.map(\.id), ["waiting", "working", "idle", "ended"])
        XCTAssertEqual(sections[0].items.map(\.agentKey), [MockData.waitingAgentKey])
        XCTAssertEqual(Set(sections[1].items.map(\.agentKey)), [MockData.workingAgentKey, MockData.officeAgentKey])
        XCTAssertEqual(sections[3].items.map(\.agentKey), [MockData.endedAgentKey], "a failed session that ended stays in its own group")
        XCTAssertEqual(store.waitingAgentCount, 1)
    }

    private func session(
        _ id: String, _ state: String, kind: String = "codex", mac: String = "local", cwd: String? = nil,
        parent: String? = nil, supervisor: String? = nil, silent: Bool = false, spawned: Bool = false,
        lastActivityAt: Int64 = 2
    ) -> AgentItem {
        AgentItem(macId: mac, macName: mac, view: AgentView(
            key: kind + ":" + id, kind: kind, kindLabel: kind, sessionId: id, title: id,
            project: ProjectRef(key: "/work/app", name: "app"), state: state, startedAt: 1,
            lastActivityAt: lastActivityAt, cwd: cwd, parentSessionId: parent, spawnedByCollab: spawned,
            supervisorSessionId: supervisor, silent: silent
        ))
    }

    private func folds(in section: AgentSection) -> [AgentFoldRow] {
        section.entries.compactMap {
            guard case .disclosure(let row) = $0 else { return nil }
            return row
        }
    }

    func testSupervisorsSortAsWorkingAndHideTheirPreviousResult() {
        var idle = session("idle", "idle")
        idle.view.lastActivityAt = 100
        let supervisors = ["waitingChildren", "parkedOnBackground"].map { reason in
            var item = session(reason, "idle")
            item.view.lastTurnResult = AgentTurnResult(outcome: "completed")
            let before = item.view
            item.view.quiescence = reason
            XCTAssertFalse(PhoneEngine.changesTheFrame(from: before, to: item.view))
            XCTAssertEqual(item.isWaitingChildren, reason == "waitingChildren")
            XCTAssertEqual(item.isParkedOnBackground, reason == "parkedOnBackground")
            XCTAssertTrue(item.isWorking)
            XCTAssertFalse(item.showsLastResult)
            XCTAssertEqual(item.effectiveBucket, "working")
            return item
        }
        let items = [idle] + supervisors
        XCTAssertEqual(items.sorted(by: PhoneEngine.agentOrder).last, idle)
        let sections = AgentSection.grouped(items)
        XCTAssertEqual(sections.map(\.id), ["working", "idle"])
        XCTAssertEqual(sections.map(\.count), [2, 1])
        XCTAssertEqual(Set(sections[0].items.map(\.id)), Set(supervisors.map(\.id)))

        for state in ["waiting", "ended"] {
            var item = supervisors[0]
            item.view.state = state
            XCTAssertFalse(item.isWaitingOnBackgroundWork)
            XCTAssertEqual(item.effectiveBucket, state)
        }
    }

    func testSectionsKeepTreesTogetherAndCountOnlyTheSectionState() throws {
        let items = [
            session("root", "idle"),
            session("worker", "working", cwd: "/work/review", parent: "other", supervisor: "root"),
            session("question", "waiting", cwd: "/work/review", parent: "worker", silent: true),
            session("ended", "ended", cwd: "/work/app", parent: "worker", supervisor: "other", spawned: true),
            session("detached", "working", parent: "root", spawned: true),
            session("other", "idle"),
            session("root", "ended", mac: "remote"),
        ]
        let sections = AgentSection.grouped(items)
        XCTAssertEqual(sections.map(\.id), ["waiting", "working", "idle", "ended"])
        XCTAssertEqual(sections.map(\.count), [1, 1, 1, 1])
        XCTAssertEqual(sections[0].items.map(\.view.sessionId), ["root", "worker", "question"])
        let fold = try XCTUnwrap(folds(in: sections[0]).first)
        XCTAssertEqual(fold.parentId, items[1].id)
        XCTAssertEqual(fold.sectionId, "waiting")
        XCTAssertEqual(fold.endedCount, 1)
        XCTAssertEqual(fold.ancestorGuides, [false])
        XCTAssertFalse(sections[0].rows[2].isLastSibling)
        let expanded = AgentSection.grouped(items, expandedFolds: [fold.parentId])
        XCTAssertEqual(expanded.map(\.count), sections.map(\.count))
        let tree = expanded[0].rows
        XCTAssertEqual(tree.map(\.item.view.sessionId), ["root", "worker", "question", "ended"])
        XCTAssertEqual(tree.map(\.item.view.state), ["idle", "working", "waiting", "ended"])
        XCTAssertEqual(tree.map(\.depth), [0, 1, 2, 2])
        XCTAssertEqual(tree.map(\.isAdopted), [false, true, false, false])
        XCTAssertEqual(tree.map(\.childDirectory), [nil, "/work/review", nil, "/work/app"])
        XCTAssertEqual(sections[1].rows.map(\.item.view.sessionId), ["detached"])
        XCTAssertEqual(sections[3].rows.first?.item.macId, "remote")
    }

    func testTreeKeepsMissingAncestorsLocalAndBoundsCyclesAndDepth() {
        var chain = [session("0", "idle")]
        for i in 1...17 {
            chain.append(session(String(i), "idle", supervisor: String(i - 1)))
        }
        let external = session("external", "idle", mac: "remote", supervisor: "0")
        let items = chain + [
            session("a", "idle", supervisor: "b"), session("b", "idle", supervisor: "a"),
            external,
            session("leaf", "idle", mac: "remote", supervisor: "external"),
        ]
        let collapsed = AgentSection.grouped(items)
        XCTAssertEqual(collapsed.flatMap(\.items).map(\.view.sessionId), ["0", "17", "a", "b", "external"])
        XCTAssertEqual(folds(in: collapsed[0]).map(\.totalCount), [16, 1])
        XCTAssertEqual(collapsed[0].count, items.count)
        let expanded = AgentSection.grouped(items, expandedFolds: [chain[0].id, external.id])
        XCTAssertEqual(expanded[0].entries.count, items.count + 2, "one disclosure reveals the whole inactive branch")
        let rows = expanded.flatMap(\.rows)
        let depths = Dictionary(uniqueKeysWithValues: rows.map { ($0.item.view.sessionId, $0.depth) })
        XCTAssertEqual(depths.count, chain.count + 4)
        XCTAssertEqual(depths["16"], 16)
        for id in ["17", "a", "b", "external"] { XCTAssertEqual(depths[id], 0) }
        XCTAssertEqual(depths["leaf"], 1)
    }

    func testActiveLeafKeepsAncestorsVisibleWithIndependentFoldsAtEachLevel() {
        let root = session("root", "idle")
        let mid = session("mid", "idle", parent: "root", supervisor: "root")
        let leaf = session("leaf", "working", parent: "mid", supervisor: "mid")
        let idle = session("idle", "idle", cwd: "/work/review", parent: "mid", supervisor: "mid")
        let nested = session("nested", "ended", parent: "other", supervisor: "idle")
        let ended = session("ended", "ended", parent: "mid", spawned: true)
        let sibling = session("sibling", "idle", supervisor: "root")
        let items = [root, mid, leaf, idle, nested, ended, sibling]
        let section = AgentSection.grouped(items)[0]
        XCTAssertEqual(section.id, "working")
        XCTAssertEqual(section.count, 1)
        XCTAssertEqual(section.entries.map(\.id), [root.id, mid.id, leaf.id, "fold::\(mid.id)", "fold::\(root.id)"])
        XCTAssertEqual(section.rows.map(\.isLastSibling), [true, false, false])
        let collapsed = folds(in: section)
        XCTAssertEqual(collapsed.map(\.parentId), [mid.id, root.id])
        XCTAssertEqual(collapsed.map(\.depth), [2, 1])
        XCTAssertEqual(collapsed.map(\.ancestorGuides), [[true], []])
        XCTAssertEqual(collapsed.map(\.idleCount), [1, 1])
        XCTAssertEqual(collapsed.map(\.endedCount), [2, 0])
        XCTAssertTrue(collapsed.allSatisfy(\.isLastSibling))

        let expanded = AgentSection.grouped(items, expandedFolds: [mid.id])[0]
        XCTAssertEqual(expanded.entries.map(\.id), [root.id, mid.id, leaf.id, collapsed[0].id, idle.id, nested.id, ended.id, collapsed[1].id])
        XCTAssertEqual(expanded.rows.map(\.depth), [0, 1, 2, 2, 3, 2])
        XCTAssertEqual(expanded.rows.map(\.isLastSibling), [true, false, false, false, true, true])
        XCTAssertEqual(expanded.rows[4].ancestorGuides, [true, true])
        XCTAssertTrue(expanded.rows[4].isAdopted)
        XCTAssertEqual(expanded.rows[4].childDirectory, "/work/app")
        XCTAssertEqual(folds(in: expanded).map(\.isLastSibling), [false, true])
    }

    func testEndedTreeFoldsAllGenerationsUnderItsRoot() throws {
        let root = session("root", "ended")
        let child = session("child", "ended", parent: "root", spawned: true)
        let leaf = session("leaf", "ended", parent: "child", spawned: true)
        let items = [root, child, leaf]
        let section = AgentSection.grouped(items)[0]
        XCTAssertEqual(section.items, [root])
        XCTAssertEqual(section.count, 3)
        let fold = try XCTUnwrap(folds(in: section).first)
        XCTAssertEqual(fold.sectionId, "ended")
        XCTAssertEqual(fold.endedCount, 2)
        let expanded = AgentSection.grouped(items, expandedFolds: [root.id])[0]
        XCTAssertEqual(expanded.entries.map(\.id), [root.id, fold.id, child.id, leaf.id])
        XCTAssertEqual(expanded.count, section.count)
    }

    func testFoldsToggleInPlaceWithStableCountsAndUniqueEntryIds() async throws {
        await make(scenario: .agentTree)
        let collapsed = store.agentSections()
        XCTAssertEqual(collapsed.map(\.id), ["working", "idle"])
        XCTAssertEqual(collapsed.map(\.count), [2, 4])
        XCTAssertEqual(collapsed[0].items.map(\.agentKey), ["antigravity:lead-main", "codex:track-api"])
        XCTAssertEqual(collapsed[1].items.map(\.agentKey), ["antigravity:past-sprint"])
        let active = try XCTUnwrap(folds(in: collapsed[0]).first)
        let past = try XCTUnwrap(folds(in: collapsed[1]).first)
        XCTAssertEqual(active.idleCount, 5)
        XCTAssertEqual(past.idleCount, 3)
        XCTAssertEqual(active.previewAgents, ["codex", "antigravity", "claude"])
        XCTAssertEqual(past.previewAgents, ["codex", "antigravity", "codex"])
        XCTAssertEqual(collapsed[0].rows.map(\.hasVisibleChildren), [true, false])
        XCTAssertEqual(collapsed[1].rows.map(\.hasVisibleChildren), [true])
        XCTAssertFalse(active.isExpanded)
        XCTAssertFalse(past.isExpanded)

        store.toggleAgentFold(active.parentId)
        let working = store.agentSections()
        XCTAssertEqual(working[0].entries[2].id, active.id)
        XCTAssertEqual(working[0].items.count, 7)
        XCTAssertEqual(working[1], collapsed[1])
        store.toggleAgentFold(past.parentId)
        let expanded = store.agentSections(filter: .mac(MockData.homeMacId))
        XCTAssertEqual(expanded.map(\.count), collapsed.map(\.count))
        XCTAssertEqual(expanded[1].entries[1].id, past.id)
        XCTAssertEqual(expanded[1].rows.map(\.depth), [0, 1, 1, 1])
        XCTAssertEqual(expanded[1].rows.map(\.isLastSibling), [true, false, false, true])
        let disclosures = expanded.flatMap { folds(in: $0) }
        XCTAssertTrue(disclosures.allSatisfy(\.isExpanded))
        XCTAssertFalse(disclosures.contains(where: \.isLastSibling))
        let ids = expanded.flatMap(\.entries).map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count)

        store.toggleAgentFold(active.parentId)
        XCTAssertEqual(store.agentSections()[1], expanded[1])
        store.toggleAgentFold(past.parentId)
        XCTAssertEqual(store.agentSections(), collapsed)
    }

    func testHasVisibleChildrenTracksActiveFoldedNestedAndLeafRows() {
        let activeRoot = session("active-root", "idle", lastActivityAt: 50)
        let activeMid = session("active-mid", "idle", parent: "active-root", supervisor: "active-root", lastActivityAt: 40)
        let workingLeaf = session("working-leaf", "working", parent: "active-mid", supervisor: "active-mid", lastActivityAt: 30)
        let idleSub = session("idle-sub", "idle", parent: "active-mid", supervisor: "active-mid", lastActivityAt: 20)
        let endedLeaf = session("ended-leaf", "ended", parent: "idle-sub", spawned: true, lastActivityAt: 10)
        let foldedRoot = session("folded-root", "idle", lastActivityAt: 9)
        let foldedChild = session("folded-child", "idle", parent: "folded-root", supervisor: "folded-root", lastActivityAt: 8)
        let standalone = session("standalone", "idle", lastActivityAt: 7)

        let items = [activeRoot, activeMid, workingLeaf, idleSub, endedLeaf, foldedRoot, foldedChild, standalone]
        let collapsed = AgentSection.grouped(items)
        XCTAssertEqual(collapsed.map(\.id), ["working", "idle"])
        // Active parent (depth 0) + nested parent (depth 1) have visible entries; working leaf does not.
        XCTAssertEqual(collapsed[0].rows.map(\.item.view.sessionId), ["active-root", "active-mid", "working-leaf"])
        XCTAssertEqual(collapsed[0].rows.map(\.hasVisibleChildren), [true, true, false])
        // Idle parent with only a collapsed fold row has visible children; standalone leaf does not.
        XCTAssertEqual(collapsed[1].rows.map(\.item.view.sessionId), ["folded-root", "standalone"])
        XCTAssertEqual(collapsed[1].rows.map(\.hasVisibleChildren), [true, false])

        let expanded = AgentSection.grouped(items, expandedFolds: [activeMid.id, foldedRoot.id])
        XCTAssertEqual(
            expanded[0].rows.map(\.item.view.sessionId),
            ["active-root", "active-mid", "working-leaf", "idle-sub", "ended-leaf"]
        )
        XCTAssertEqual(expanded[0].rows.map(\.hasVisibleChildren), [true, true, false, true, false])
        XCTAssertEqual(expanded[1].rows.map(\.item.view.sessionId), ["folded-root", "folded-child", "standalone"])
        XCTAssertEqual(expanded[1].rows.map(\.hasVisibleChildren), [true, false, false])
    }

    func testFoldPreviewAgentsPrioritizesDistinctKindsAndCapsAtThree() throws {
        // Case 1: Mixed with >3 distinct kinds and duplicates — distinct first in child display order, capped at 3.
        let lead = session("lead", "working", kind: "antigravity", lastActivityAt: 100)
        let mixedItems = [
            lead,
            session("c1", "idle", kind: "codex", parent: "lead", supervisor: "lead", lastActivityAt: 90),
            session("c2", "idle", kind: "codex", parent: "lead", supervisor: "lead", lastActivityAt: 80),
            session("c3", "idle", kind: "claude", parent: "lead", supervisor: "lead", lastActivityAt: 70),
            session("c4", "idle", kind: "cursor", parent: "lead", supervisor: "lead", lastActivityAt: 60),
            session("c5", "idle", kind: "grok", parent: "lead", supervisor: "lead", lastActivityAt: 50),
        ]
        let mixedFold = try XCTUnwrap(folds(in: AgentSection.grouped(mixedItems)[0]).first)
        XCTAssertEqual(mixedFold.previewAgents, ["codex", "claude", "cursor"])

        // Case 2: Fewer than 3 distinct kinds with >=3 total — distinct first, then fill remaining slots up to 3.
        let fillRoot = session("fill-root", "idle", kind: "antigravity", lastActivityAt: 100)
        let fillItems = [
            fillRoot,
            session("f1", "idle", kind: "codex", parent: "fill-root", supervisor: "fill-root", lastActivityAt: 90),
            session("f2", "idle", kind: "codex", parent: "fill-root", supervisor: "fill-root", lastActivityAt: 80),
            session("f3", "idle", kind: "codex", parent: "fill-root", supervisor: "fill-root", lastActivityAt: 70),
            session("f4", "idle", kind: "claude", parent: "fill-root", supervisor: "fill-root", lastActivityAt: 60),
        ]
        let fillFold = try XCTUnwrap(folds(in: AgentSection.grouped(fillItems)[0]).first)
        XCTAssertEqual(fillFold.previewAgents, ["codex", "claude", "codex"])

        // Case 3: Homogeneous 5 sessions — capped at 3 logos.
        let sameRoot = session("same-root", "idle", kind: "antigravity", lastActivityAt: 100)
        let sameItems = [sameRoot] + (1...5).map { i in
            session("s\(i)", "idle", kind: "codex", parent: "same-root", supervisor: "same-root", lastActivityAt: Int64(100 - i))
        }
        let sameFold = try XCTUnwrap(folds(in: AgentSection.grouped(sameItems)[0]).first)
        XCTAssertEqual(sameFold.previewAgents, ["codex", "codex", "codex"])

        // Case 4: Fewer than 3 folded sessions (1 and 2, including nested subtree) — length matches totalCount.
        let oneRoot = session("one-root", "idle", lastActivityAt: 100)
        let oneFold = try XCTUnwrap(folds(in: AgentSection.grouped([
            oneRoot,
            session("o1", "idle", kind: "claude", parent: "one-root", supervisor: "one-root", lastActivityAt: 90),
        ])[0]).first)
        XCTAssertEqual(oneFold.previewAgents, ["claude"])

        let twoRoot = session("two-root", "ended", kind: "antigravity", lastActivityAt: 100)
        let twoFold = try XCTUnwrap(folds(in: AgentSection.grouped([
            twoRoot,
            session("t1", "ended", kind: "codex", parent: "two-root", spawned: true, lastActivityAt: 90),
            session("t2", "ended", kind: "claude", parent: "t1", spawned: true, lastActivityAt: 80),
        ])[0]).first)
        XCTAssertEqual(twoFold.totalCount, 2)
        XCTAssertEqual(twoFold.previewAgents, ["codex", "claude"])
    }

    func testFiltersNarrowTheAgents() async {
        await make()
        XCTAssertEqual(store.agentItems(filter: .all).count, 6)
        XCTAssertEqual(store.agentItems(filter: .mac(MockData.officeMacId)).map(\.agentKey).sorted(), [MockData.officeAgentKey, MockData.unsupportedAgentKey].sorted())
        store.agentFilter = .mac(MockData.officeMacId)
        XCTAssertEqual(store.agentItems().count, 2)
        XCTAssertEqual(store.agentSections().map(\.id), ["working", "idle"])
    }

    func testAFailedResultDoesNotMoveAnAgentOutOfItsStateGroup() async {
        await make()
        await backend.setAgentResult(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey,
            result: AgentTurnResult(outcome: "failed", reason: "runtime_error", at: 123_000))
        await eventually { self.store.agent(id: self.working.id)?.view.state == "idle" }
        let sections = store.agentSections()
        XCTAssertEqual(sections.map(\.id), ["waiting", "working", "idle", "ended"], "there is no separate group for failures")
        XCTAssertTrue(sections[2].items.map(\.agentKey).contains(MockData.workingAgentKey))
        XCTAssertEqual(store.agent(id: working.id)?.lastTurnFellShort, true)
    }

    func testAMessageToAnIdleAgentStartsANewRoundAndClearsItsOldResult() async throws {
        await make(scenario: .agentResults)
        let item = try XCTUnwrap(store.agent(id: AgentItem.key(MockData.homeMacId, MockData.endedAgentKey)))
        XCTAssertTrue(item.lastTurnFellShort)
        let composer = store.interjectComposer(for: item)
        composer.text = "Please continue"
        let outcome = try await store.send(composer, to: item)
        XCTAssertEqual(outcome.status, "delivered")
        XCTAssertEqual(outcome.notificationRegistered, true)
        XCTAssertEqual(composer.text, "")
        await eventually { self.store.agent(id: item.id)?.view.state == "working" }
        XCTAssertNil(store.agent(id: item.id)?.view.lastTurnResult)
        let records = await backend.interjects
        XCTAssertEqual(records.map(\.text), ["Please continue"])
    }

    func testAFullNotificationListDoesNotHideASuccessfulSend() async throws {
        await make(scenario: .agentResults)
        await backend.setFollowLimit(2)
        let item = try XCTUnwrap(store.agent(id: AgentItem.key(MockData.homeMacId, MockData.endedAgentKey)))
        let composer = store.interjectComposer(for: item)
        composer.text = "Please continue"
        let outcome = try await store.send(composer, to: item)
        XCTAssertEqual(outcome.status, "delivered")
        XCTAssertEqual(outcome.notificationRegistered, false)
        XCTAssertNotNil(store.banner, "the result row disappears when the new round starts, so the warning must outlive it")
        await eventually { self.store.agent(id: item.id)?.view.state == "working" }
    }

    // MARK: follow

    func testFollowingAndUnfollowingChangesTheList() async {
        await make()
        let waiting = store.agent(id: AgentItem.key(MockData.homeMacId, MockData.waitingAgentKey))!
        XCTAssertFalse(waiting.view.followed)
        let followed = await store.setFollow(waiting, on: true)
        XCTAssertTrue(followed)
        await eventually { self.store.agent(id: waiting.id)?.view.followed == true }
        XCTAssertEqual(store.state.agents.filter(\.view.followed).count, 4)
        await store.setFollow(waiting, on: false)
        await eventually { self.store.agent(id: waiting.id)?.view.followed == false }
    }

    func testTheFollowLimitRefusesQuietlyAndKeepsTheList() async {
        await make()
        await backend.setFollowLimit(2)
        let waiting = store.agent(id: AgentItem.key(MockData.homeMacId, MockData.waitingAgentKey))!
        let followed = await store.setFollow(waiting, on: true)
        XCTAssertFalse(followed, "the home Mac already follows two Agents")
        XCTAssertNil(store.banner, "nobody asked for a follow on the screen: nothing to tell")
        XCTAssertEqual(store.agent(id: waiting.id)?.view.followed, false)
    }

    func testFollowEventsBecomeBannersUnlessThePageIsOpen() async {
        await make()
        await backend.simulateFollowEvent(kind: "done")
        await eventually { self.store.banner != nil }
        XCTAssertEqual(store.banner?.kind, .agent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey, event: "done"))
        XCTAssertEqual(store.banner?.title, "Fix flaky popup tests")
        store.dismissBanner()

        store.openAgent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey)
        XCTAssertEqual(store.tab, .agents)
        await backend.simulateFollowEvent(kind: "failed")
        try? await Task.sleep(for: .milliseconds(80))
        XCTAssertNil(store.banner, "that Agent's page shows it already")

        store.agentPath = []
        await store.setForeground(false)
        await eventually { !self.store.state.foreground }
        await backend.simulateFollowEvent(kind: "done")
        try? await Task.sleep(for: .milliseconds(80))
        XCTAssertNil(store.banner, "pushes cover the background")
    }

    // MARK: notifications

    func testTappingAFollowNotificationOpensTheAgentAndARequestOneOpensTheRequest() async {
        await make()
        let agentKey = MockData.workingAgentKey
        store.openNotification(macId: MockData.homeMacId, rid: agentKey, kind: "follow.done")
        XCTAssertEqual(store.tab, .agents)
        XCTAssertEqual(store.agentPath, [AgentItem.key(MockData.homeMacId, agentKey)])

        let request = store.state.inbox.first!
        store.openNotification(macId: request.macId, rid: request.requestId, kind: "ask")
        XCTAssertEqual(store.tab, .inbox)
        XCTAssertEqual(store.inboxPath, [request.id])
    }

    func testANotificationForWhatIsOnScreenIsNotShownAgain() async {
        await make()
        let request = store.state.inbox.first!
        XCTAssertTrue(store.coversNotification(macId: request.macId, rid: request.requestId, kind: "ask"))
        XCTAssertTrue(store.coversNotification(macId: MockData.homeMacId, rid: MockData.workingAgentKey, kind: "follow.waiting"))
        XCTAssertFalse(store.coversNotification(macId: MockData.homeMacId, rid: "unknown", kind: "ask"))
        XCTAssertFalse(store.coversNotification(macId: MockData.homeMacId, rid: "claude:unknown", kind: "follow.done"))
    }

    /// The Macs the app asked the backend to check the link of, once the asynchronous call went through.
    private func linkChecks() async -> [String] {
        try? await Task.sleep(for: .milliseconds(80))
        return await backend.linkChecks
    }

    func testANotificationForARequestTheInboxLacksHasTheLinkChecked() async {
        await make()
        let request = store.state.inbox.first!
        // What the inbox holds, news that a request was handled and an Agent's news say nothing
        // about a request the phone missed.
        store.noteUnknownRequest(macId: request.macId, rid: request.requestId, kind: "ask")
        store.noteUnknownRequest(macId: MockData.homeMacId, rid: "unknown", kind: "resolved")
        store.noteUnknownRequest(macId: MockData.homeMacId, rid: "claude:unknown", kind: "follow.done")
        store.noteUnknownRequest(macId: MockData.homeMacId, rid: "unknown", kind: nil)
        let none = await linkChecks()
        XCTAssertTrue(none.isEmpty)

        store.noteUnknownRequest(macId: MockData.homeMacId, rid: "unknown", kind: "ask")
        let checked = await linkChecks()
        XCTAssertEqual(checked, [MockData.homeMacId])
    }

    func testARequestThatLeftTheInboxJustNowIsNotAMissingOne() async {
        await make()
        let request = store.state.inbox.first!
        // It ended a moment ago: the inbox lost it, but the app still knows it (its page stays open).
        await backend.simulateFinishedElsewhere(requestId: request.requestId)
        await eventually { self.store.item(id: request.id) == nil }
        XCTAssertNotNil(store.displayItem(id: request.id))
        store.noteUnknownRequest(macId: request.macId, rid: request.requestId, kind: "ask")
        let checks = await linkChecks()
        XCTAssertTrue(checks.isEmpty)
    }

    func testNoLinkIsCheckedForANotificationWhileTheAppIsInTheBackground() async {
        await make()
        await store.setForeground(false)
        await eventually { !self.store.state.foreground }
        store.noteUnknownRequest(macId: MockData.homeMacId, rid: "unknown", kind: "ask")
        let checks = await linkChecks()
        XCTAssertTrue(checks.isEmpty)
    }

    // MARK: watch

    func testTheLiveFramesFollowThePageOnTheStack() async {
        await make()
        let id = working.id
        store.openAgent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey)
        XCTAssertEqual(store.agentPath, [id])
        await eventually("a frame") { self.store.watchState(id: id)?.frame != nil }
        XCTAssertEqual(store.watchState(id: id)?.frame?.phase, "working")
        // The mock keeps advancing the frames while the page is open.
        await eventually("a later frame") { (self.store.watchState(id: id)?.seq ?? 0) > 1 }

        store.agentPath = []
        await eventually("the watch is closed") { self.store.watchState(id: id) == nil }
    }

    // MARK: lean list

    func testAWorkingRowShowsItsLiveActivityOnlyWhenThePhoneIsKeptCurrentOnIt() async throws {
        await make()
        let workingItem = working
        let idle = try XCTUnwrap(store.state.agents.first { $0.view.state == "idle" })
        let waiting = try XCTUnwrap(store.state.agents.first { $0.view.state == "waiting" })
        XCTAssertFalse(store.state.macs.contains { $0.caps.leanAgents }, "the demo Macs predate the lean list")
        XCTAssertTrue(store.showsLiveActivity(of: workingItem), "a Mac that sends every step")

        // A Mac that leaves the activity of a working Agent nobody watches out of the list.
        await backend.offerLeanAgents()
        await eventually("the Macs' capability") { self.store.state.macs.allSatisfy(\.caps.leanAgents) }
        XCTAssertFalse(store.showsLiveActivity(of: working), "what the phone holds of it is old")
        XCTAssertTrue(store.showsLiveActivity(of: idle), "every change of an Agent that is not working is sent")
        XCTAssertTrue(store.showsLiveActivity(of: waiting))

        // The Agent whose page is open is watched, and the Mac keeps its row current.
        store.openAgent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey)
        XCTAssertTrue(store.showsLiveActivity(of: working))
        let other = try XCTUnwrap(store.state.agents.first { $0.view.state == "working" && $0.id != workingItem.id })
        XCTAssertFalse(store.showsLiveActivity(of: other), "another working Agent is not")

        store.agentPath = []
        XCTAssertFalse(store.showsLiveActivity(of: working))
    }

    func testAnEndedAgentStaysOnItsPageAfterItLeavesTheList() async {
        await make()
        let id = working.id
        store.openAgent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey)
        await backend.dropAgent(macId: MockData.homeMacId, agentKey: MockData.workingAgentKey)
        await eventually { self.store.agent(id: id) == nil }
        XCTAssertEqual(store.displayAgent(id: id)?.agentKey, MockData.workingAgentKey, "the page keeps the last known version")
    }

    // MARK: interjections

    func testAMessageToAWorkingAgentIsQueuedUntilItIsRead() async throws {
        await make()
        await backend.setInterjectConsumeDelay(nil)
        let item = working
        let outcome = try await store.interject(item, text: "Please also add a test", files: [], clientMsgId: nil, progress: { _ in })
        XCTAssertEqual(outcome, InterjectOutcome(status: "queued", pending: 1))
        await eventually { self.store.agent(id: item.id)?.view.pendingInterject == 1 }

        await backend.consumeInterjects(macId: item.macId, agentKey: item.agentKey)
        await eventually { self.store.agent(id: item.id)?.view.pendingInterject == 0 }
        await eventually("the notice") { self.store.consumed[item.id] != nil }
    }

    func testAMessageToAnAgentThatIsNotWorkingIsRefused() async throws {
        await make()
        let idle = store.agent(id: AgentItem.key(MockData.homeMacId, MockData.idleAgentKey))!
        do {
            _ = try await store.interject(idle, text: "Hello", files: [], clientMsgId: nil, progress: { _ in })
            XCTFail("an idle Agent does not read messages")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "notWorking")
        }
        let unsupported = store.agent(id: AgentItem.key(MockData.officeMacId, MockData.unsupportedAgentKey))!
        do {
            _ = try await store.interject(unsupported, text: "Hello", files: [], clientMsgId: nil, progress: { _ in })
            XCTFail("Codex App sessions cannot be reached")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "unsupported")
        }
    }

    func testRecallTakesOnlyPlainTextAndLeavesAttachmentsQueued() async throws {
        await make()
        await backend.setInterjectConsumeDelay(nil)
        let item = working
        _ = try await store.interject(item, text: "First", files: [], clientMsgId: nil, progress: { _ in })
        let file = UploadSource(name: "note.txt", mime: "text/plain", data: Data("note".utf8), isImage: false)
        _ = try await store.interject(item, text: "With file", files: [file], clientMsgId: nil, progress: { _ in })
        _ = try await store.interject(item, text: "Second", files: [], clientMsgId: nil, progress: { _ in })
        await eventually { self.working.view.pendingInterject == 3 && self.working.view.editableInterject == 2 }

        let text = try await store.recallInterject(item)
        XCTAssertEqual(text, "First\n\nSecond")
        await eventually { self.working.view.pendingInterject == 1 && self.working.view.editableInterject == 0 }
        let remaining = try await backend.queryInterject(macId: item.macId, agentKey: item.agentKey)
        XCTAssertEqual(remaining.text, "With file")
    }

    func testMockRecallReplaysWithoutTakingNewMessages() async throws {
        await make()
        await backend.setInterjectConsumeDelay(nil)
        let item = working
        func take() async throws -> InterjectInfo {
            try await backend.queryInterject(macId: item.macId, agentKey: item.agentKey, editable: true, take: true, clientMsgId: "recall")
        }
        _ = try await store.interject(item, text: "Original", files: [], clientMsgId: nil, progress: { _ in })
        let original = try await take()
        XCTAssertEqual(original.text, "Original")
        _ = try await store.interject(item, text: "New", files: [], clientMsgId: nil, progress: { _ in })
        let replay = try await take()
        XCTAssertEqual(replay, original)
        let remaining = try await backend.queryInterject(macId: item.macId, agentKey: item.agentKey)
        XCTAssertEqual(remaining.text, "New")
    }

    func testRecallAndSendAreMutuallyExclusive() async throws {
        await make()
        let item = working
        let composer = store.interjectComposer(for: item)
        composer.text = "Draft"
        composer.isSending = true
        XCTAssertTrue(composer.isDraftLocked)
        do {
            _ = try await store.recallInterject(item)
            XCTFail("Cannot recall during send")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "controlStarting")
        }
        XCTAssertNil(composer.pendingRecallId)
        composer.isSending = false
        composer.isRecalling = true
        XCTAssertTrue(composer.isDraftLocked)
        XCTAssertFalse(composer.canSend)
        do {
            _ = try await store.send(composer, to: item)
            XCTFail("Cannot send during recall")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "controlStarting")
        }
        XCTAssertEqual(composer.text, "Draft")
        XCTAssertNil(composer.pendingMessageId)
    }

    func testUncertainDeliveryRetainsTheDraftAndIdentityUntilTheChatIsReviewed() async throws {
        await make()
        let item = working
        let composer = store.interjectComposer(for: item)
        composer.text = "Please continue"
        let attachment = try composer.addAttachment(name: "note.txt", mime: "text/plain", data: Data("note".utf8), isImage: false)
        for reason in ["desktopUnknown", "controlUnknown", "interrupted", "conflict", "terminalLeftover"] {
            composer.confirmDeliveryReviewed()
            composer.pendingMessageId = "same-message"
            await backend.setNextInterjectFailure(reason)
            do {
                _ = try await store.send(composer, to: item)
                XCTFail("expected an uncertain delivery")
            } catch BackendError.rejected(let actual) {
                XCTAssertEqual(actual, reason)
            }
            XCTAssertEqual(composer.pendingMessageId, "same-message")
            XCTAssertTrue(store.needsAgentDeliveryReview(item))
            XCTAssertTrue(composer.isDraftLocked)
            XCTAssertFalse(composer.canSend)
            do {
                _ = try await store.send(composer, to: item)
                XCTFail("expected review to block resending")
            } catch BackendError.rejected(let blocked) {
                XCTAssertEqual(blocked, "controlUnknown")
            }
            XCTAssertEqual(composer.pendingMessageId, "same-message")
            XCTAssertEqual(composer.text, "Please continue")
            XCTAssertEqual(composer.attachments.map(\.id), [attachment.id])
            XCTAssertFalse(composer.isSending)
        }
        store.confirmAgentDeliveryReviewed(item)
        XCTAssertNil(composer.pendingMessageId)
        XCTAssertFalse(composer.needsDeliveryReview)
        XCTAssertEqual(composer.text, "Please continue")
        _ = try await store.send(composer, to: item)
        XCTAssertEqual(composer.text, "")
    }

    func testADefiniteDesktopRefusalKeepsTheDraftButAllowsAFreshAttempt() async throws {
        await make()
        let item = working
        let composer = store.interjectComposer(for: item)
        composer.text = "Continue"
        await backend.setNextInterjectFailure("desktopSendFailed")
        do {
            _ = try await store.send(composer, to: item)
            XCTFail("expected a refusal")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "desktopSendFailed")
        }
        XCTAssertNil(composer.pendingMessageId)
        XCTAssertFalse(composer.needsDeliveryReview)
        XCTAssertEqual(composer.text, "Continue")
        _ = try await store.send(composer, to: item)
        XCTAssertEqual(composer.text, "")
        XCTAssertNil(composer.pendingMessageId)
    }

    // MARK: new tasks

    func testTheNewTaskFormUsesTheFirstAvailableMacWithoutAPreference() async {
        await make()
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
    }

    func testClosingTheNewTaskSheetStopsTheFilesStillBeingPrepared() async throws {
        await make()
        store.presentNewTask()
        let composer = try XCTUnwrap(store.taskComposer)
        let operation = Task<Void, Never> { try? await Task.sleep(for: .seconds(60)) }
        composer.attachmentPreparation.operation = operation
        store.dismissNewTask()
        XCTAssertTrue(operation.isCancelled)
        XCTAssertNil(store.taskComposer)
    }

    func testInterjectSourcesKeepTheDraftAttachmentId() async throws {
        await make()
        let item = working
        let composer = store.interjectComposer(for: item)
        let attachment = try composer.addAttachment(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false)
        let first = try composer.sources()
        let retry = try composer.sources()
        XCTAssertEqual(first.map(\.draftAttachmentId), [attachment.id])
        XCTAssertEqual(retry.map(\.draftAttachmentId), [attachment.id])

        // A definite refusal starts a fresh attempt with a rotated upload ID (safe for older Macs).
        await backend.setNextInterjectFailure("desktopSendFailed")
        do {
            _ = try await store.send(composer, to: item)
            XCTFail("expected definite refusal")
        } catch BackendError.rejected("desktopSendFailed") {}
        let rotated = try composer.sources().compactMap(\.draftAttachmentId)
        XCTAssertEqual(rotated.count, 1)
        XCTAssertNotEqual(rotated, [attachment.id])
        XCTAssertEqual(try composer.sources().compactMap(\.draftAttachmentId), rotated)
    }

    func testPhotosForAnAgentAreToldApartByName() async throws {
        await make()
        let composer = store.interjectComposer(for: working)
        let first = try composer.addAttachment(name: "Photo.jpg", mime: "image/jpeg", data: Data([1]), isImage: true)
        let second = try composer.addAttachment(name: "Photo.jpg", mime: "image/jpeg", data: Data([2]), isImage: true)
        XCTAssertEqual([first, second].map(\.name), ["Photo.jpg", "Photo-2.jpg"])
        XCTAssertEqual(try composer.sources().map(\.data), [Data([1]), Data([2])])
    }

    func testTheSelectedTaskMacSurvivesCancellationAndReopeningTheApp() async {
        let suite = "ah-task-mac-" + UUID().uuidString
        defer { UserDefaults().removePersistentDomain(forName: suite) }
        await make(defaults: UserDefaults(suiteName: suite)!)
        store.presentNewTask()
        store.selectTaskMac(MockData.officeMacId)
        store.dismissNewTask()
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)

        await make(defaults: UserDefaults(suiteName: suite)!)
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
    }

    func testAnOfflinePreferredTaskMacFallsBackWithoutLosingThePreference() async {
        await make()
        store.presentNewTask()
        store.selectTaskMac(MockData.officeMacId)
        store.dismissNewTask()
        await backend.setLink(.macOffline, for: MockData.officeMacId)
        await eventually { self.store.taskMacs.map(\.id) == [MockData.homeMacId] }
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
        store.dismissNewTask()

        await backend.setLink(.online, for: MockData.officeMacId)
        await eventually { self.store.taskMacs.count == 2 }
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
    }

    func testAnExplicitTaskMacTakesPrecedenceWithoutReplacingThePreference() async {
        await make()
        store.presentNewTask()
        store.selectTaskMac(MockData.officeMacId)
        store.dismissNewTask()
        store.presentNewTask(macId: MockData.homeMacId)
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
        store.dismissNewTask()
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
    }

    func testExplicitlySelectingTheFallbackMacReplacesThePreference() async {
        await make()
        store.presentNewTask()
        store.selectTaskMac(MockData.officeMacId)
        store.dismissNewTask()
        await backend.setLink(.macOffline, for: MockData.officeMacId)
        await eventually { self.store.taskMacs.count == 1 }
        store.presentNewTask()
        store.selectTaskMac(MockData.homeMacId)
        store.dismissNewTask()

        await backend.setLink(.online, for: MockData.officeMacId)
        await eventually { self.store.taskMacs.count == 2 }
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
    }

    func testAnUnpairedPreferredTaskMacFallsBackAndNoAvailableMacLeavesTheFormClosed() async {
        await make()
        store.presentNewTask()
        store.selectTaskMac(MockData.officeMacId)
        store.dismissNewTask()
        await backend.unpair(macId: MockData.officeMacId)
        await eventually { self.store.state.macs.count == 1 }
        store.presentNewTask()
        XCTAssertEqual(store.taskComposer?.macId, MockData.homeMacId)
        store.dismissNewTask()

        await backend.setLink(.macOffline, for: MockData.homeMacId)
        await eventually { self.store.taskMacs.isEmpty }
        store.presentNewTask()
        XCTAssertFalse(store.isTaskSheetPresented)
    }

    func testTheNewTaskFormStartsOnAMacThatCanRunTasks() async {
        await make()
        XCTAssertEqual(store.taskMacs.map(\.id).sorted(), [MockData.homeMacId, MockData.officeMacId].sorted())
        store.presentNewTask(macId: MockData.homeMacId)
        let composer = try? XCTUnwrap(store.taskComposer)
        XCTAssertEqual(composer?.macId, MockData.homeMacId)
        await eventually("the choices") {
            if case .ready? = self.store.state.taskOptions[MockData.homeMacId] { return composer?.workspaceId != nil }
            return false
        }
        XCTAssertEqual(composer?.workspaceId, "ws-humaninloop", "the pinned workspace")
        XCTAssertEqual(composer?.agentKind, "claude", "the first Agent that is ready")
        await eventually("the TODOs of the workspace") { self.store.state.todos(macId: MockData.homeMacId, workspaceId: "ws-humaninloop") != nil }
    }

    func testAMacThatCannotRunTasksExplainsWhy() async {
        await make()
        store.presentNewTask(macId: MockData.officeMacId)
        await eventually("the choices") {
            if case .ready? = self.store.state.taskOptions[MockData.officeMacId] { return true }
            return false
        }
        guard case .ready(let options)? = store.state.taskOptions[MockData.officeMacId] else { return XCTFail("no options") }
        XCTAssertFalse(options.enabled)
        XCTAssertEqual(options.blocked, "noTerminal")
        XCTAssertNil(store.taskComposer?.draft(options: options))
    }

    func testSkillCatalogTracksTheComposerDestinationAndRefreshesOnRequest() async throws {
        await make()
        store.presentNewTask(macId: MockData.homeMacId)
        let composer = try XCTUnwrap(store.taskComposer)
        func catalog() -> TaskSkills? {
            guard case .ready(let reply) = store.taskSkillsState(for: composer) else { return nil }
            return reply
        }
        await eventually("the default agent's catalog") { catalog()?.agentKind == "claude" }
        XCTAssertEqual(catalog()?.deliveryMode, .firstNativeRestGuided)
        XCTAssertTrue(store.taskSkillsSupported(for: MockData.homeMacId))

        store.selectTaskAgent("codex")
        await eventually("the selected agent's catalog") { catalog()?.agentKind == "codex" }
        let codex = try XCTUnwrap(catalog())
        XCTAssertEqual(codex.deliveryMode, .nativeMulti)
        XCTAssertEqual(Set(codex.skills.map(\.scope)), [.project, .user, .plugin, .builtin])
        composer.addSkill("ios-testflight")
        XCTAssertEqual(composer.skillState(for: "ios-testflight", skillsSupported: true, catalogState: store.taskSkillsState(for: composer)), .available)

        store.selectTaskWorkspace("ws-site")
        await eventually("the selected workspace's catalog") { catalog()?.workspaceId == "ws-site" }
        XCTAssertEqual(composer.selectedSkills, ["ios-testflight"])
        XCTAssertTrue(composer.hasUnavailableSkills(skillsSupported: true, catalogState: store.taskSkillsState(for: composer)))
        let site = try XCTUnwrap(catalog())
        store.loadTaskSkills(forceReload: true)
        await eventually("a fresh reply for the same selection") {
            guard let reply = catalog() else { return false }
            return reply.workspaceId == site.workspaceId && reply.reqId != site.reqId
        }

        store.selectTaskMac(MockData.officeMacId)
        XCTAssertFalse(store.taskSkillsSupported(for: MockData.officeMacId))
        XCTAssertNil(store.taskSkillsState(for: composer))
        XCTAssertEqual(composer.selectedSkills, ["ios-testflight"])
        XCTAssertTrue(composer.hasUnavailableSkills(skillsSupported: false, catalogState: nil))

        store.selectTaskMac(MockData.homeMacId)
        await eventually("the initial workspace on the capable Mac") {
            guard let reply = catalog() else { return false }
            return reply.workspaceId == "ws-humaninloop" && reply.reqId != codex.reqId
        }
    }

    func testStoreValidatesSkillsAndSubmitsASkillOnlyTask() async throws {
        await make()
        store.presentNewTask(macId: MockData.homeMacId)
        let composer = try XCTUnwrap(store.taskComposer)
        await eventually("the task catalog") {
            if case .ready? = self.store.taskSkillsState(for: composer) { return true }
            return false
        }
        composer.permissionChoice = .standard
        composer.addSkill("review")
        composer.addSkill("missing")
        let blocked = try await store.createTask()
        XCTAssertNil(blocked)

        composer.removeSkill("missing")
        let submitted = try await store.createTask()
        let id = try XCTUnwrap(submitted)
        await eventually("skill-only task matched") { self.store.task(id: id)?.stage == "watching" }
        XCTAssertEqual(store.task(id: id)?.skills, ["review"])
        let drafts = await backend.createdTasks
        XCTAssertEqual(drafts.map(\.skills), [["review"]])
        XCTAssertEqual(drafts.map(\.text), [""])
    }

    func testSwitchingTheMacStartsOverWithItsOwnChoices() async {
        await make()
        store.presentNewTask(macId: MockData.homeMacId)
        await eventually { self.store.taskComposer?.workspaceId != nil }
        store.taskComposer?.text = "Keep my words"
        store.selectTaskMac(MockData.officeMacId)
        XCTAssertEqual(store.taskComposer?.macId, MockData.officeMacId)
        XCTAssertNil(store.taskComposer?.workspaceId)
        XCTAssertEqual(store.taskComposer?.text, "Keep my words", "what the user typed stays")
    }

    func testANewTaskBecomesAFollowedAgent() async throws {
        await make()
        store.presentNewTask(macId: MockData.homeMacId)
        await eventually { self.store.taskComposer?.workspaceId != nil }
        store.taskComposer?.text = "Add a dark mode toggle"
        let early = try await store.createTask()
        XCTAssertNil(early, "the Mac asks and the user has not chosen how the Agent may act")
        store.taskComposer?.permissionChoice = .standard
        let id = try await store.createTask()
        let taskId = try XCTUnwrap(id)
        await eventually("watching") { self.store.task(id: taskId)?.stage == "watching" }
        let task = try XCTUnwrap(store.task(id: taskId))
        XCTAssertTrue(task.foundAgent)
        let agent = try XCTUnwrap(store.agent(id: AgentItem.key(MockData.homeMacId, try XCTUnwrap(task.agentKey))))
        XCTAssertTrue(agent.view.followed)
        XCTAssertEqual(agent.view.state, "working")
        let drafts = await backend.createdTasks
        XCTAssertEqual(drafts.first?.workspaceName, "HumanInLoop")
        XCTAssertEqual(drafts.first?.permission, "default")
        XCTAssertEqual(drafts.first?.text, "Add a dark mode toggle")
    }

    func testAFailedTaskShowsTheReason() async throws {
        await make()
        await backend.setFailNextTask("terminalFailed")
        store.presentNewTask(macId: MockData.homeMacId)
        await eventually { self.store.taskComposer?.workspaceId != nil }
        store.taskComposer?.text = "Do it"
        store.taskComposer?.permissionChoice = .standard
        let created = try await store.createTask()
        let taskId = try XCTUnwrap(created)
        await eventually("failed") { self.store.task(id: taskId)?.stage == "failed" }
        XCTAssertEqual(store.task(id: taskId)?.reason, "terminalFailed")
        XCTAssertEqual(store.task(id: taskId)?.canRetry, false)
        await store.dismissTask(taskId)
        await eventually("the task is gone") { self.store.task(id: taskId) == nil }
    }

    func testAnIncompleteFormSendsNothing() async throws {
        await make()
        store.presentNewTask(macId: MockData.homeMacId)
        await eventually { self.store.taskComposer?.workspaceId != nil }
        let id = try await store.createTask()
        XCTAssertNil(id, "no text and no TODO")
        let created = await backend.createdTasks
        XCTAssertTrue(created.isEmpty)
    }

    // MARK: slot

    func testTakingOverQuestionsMarksTheMacAsActive() async throws {
        await make()
        let home = try XCTUnwrap(store.macs.first { $0.id == MockData.homeMacId })
        XCTAssertEqual(home.slot?.active, false)
        try await store.takeSlot(home)
        await eventually { self.store.macs.first { $0.id == MockData.homeMacId }?.slot?.active == true }
    }

    func testTimedOutSendAllowsRetryButLocksDraftAndQueueUntilReviewed() async throws {
        await make()
        await backend.setInterjectConsumeDelay(nil)
        let item = working
        _ = try await store.interject(item, text: "Queued", files: [], clientMsgId: nil, progress: { _ in })
        let composer = store.interjectComposer(for: item)
        composer.text = "Draft"
        composer.pendingMessageId = "timed-out-msg"
        XCTAssertTrue(composer.isDraftLocked)
        XCTAssertTrue(composer.canSend)
        do {
            _ = try await store.recallInterject(item)
            XCTFail("expected recall to refuse while a timed-out send holds pendingMessageId")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "controlStarting")
        }
        do {
            try await store.clearInterject(item)
            XCTFail("expected withdraw to refuse while a timed-out send holds pendingMessageId")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "controlStarting")
        }

        let changed = expectation(description: "The pending message ID is observable")
        withObservationTracking {
            _ = composer.pendingMessageId
        } onChange: {
            changed.fulfill()
        }
        store.confirmAgentDeliveryReviewed(item)
        await fulfillment(of: [changed], timeout: 1)
        XCTAssertNil(composer.pendingMessageId)
        XCTAssertFalse(composer.isDraftLocked)
        XCTAssertEqual(composer.text, "Draft")
        let recalled = try await store.recallInterject(item)
        XCTAssertEqual(recalled, "Queued")
        try await store.clearInterject(item)
    }

    func testFreshRecallDoesNotPersistAnIdWhenOfflineOrBusy() async throws {
        let suite = "ah.test.recall.presend.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        await make(defaults: defaults)
        let item = working
        let composer = store.interjectComposer(for: item)
        for error in [BackendError.macOffline, .unavailable("busy")] {
            await backend.setNextInterjectQueryFailure(error)
            do {
                _ = try await store.recallInterject(item)
                XCTFail("Expected the recall to fail before sending")
            } catch let actual as BackendError {
                XCTAssertEqual(actual, error)
            }
            XCTAssertNil(composer.pendingRecallId)
            XCTAssertNil(defaults.dictionary(forKey: "ah.agent.pendingRecalls"))
        }
    }

    func testDismissPendingRecallClearsMemoryAndPersistedDefaults() async throws {
        let suite = "ah.test.recall.dismiss.\(UUID().uuidString)"
        let sharedDefaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { sharedDefaults.removePersistentDomain(forName: suite) }

        await make(defaults: sharedDefaults)
        let item = working
        sharedDefaults.set([item.id: "stuck-recall-id"], forKey: "ah.agent.pendingRecalls")
        XCTAssertEqual(store.interjectComposer(for: item).pendingRecallId, "stuck-recall-id")
        store.dismissPendingRecall(item)
        XCTAssertNil(store.interjectComposer(for: item).pendingRecallId)
        XCTAssertNil(sharedDefaults.dictionary(forKey: "ah.agent.pendingRecalls"))
    }

    func testPendingRecallIdPersistsAcrossAppStoreRelaunchAndRecoversDraft() async throws {
        let suite = "ah.test.recall.\(UUID().uuidString)"
        let sharedDefaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { sharedDefaults.removePersistentDomain(forName: suite) }

        await make(defaults: sharedDefaults)
        await backend.setInterjectConsumeDelay(nil)
        let item = working

        let composer = store.interjectComposer(for: item)
        composer.text = "keep this draft"
        _ = try await store.send(composer, to: item)
        await eventually { self.store.agent(id: item.id)?.view.pendingInterject == 1 }

        // Simulate a lost reply: the Mac already took the editable draft into its recall journal while the phone saved recallId.
        let recallId = "recall-persisted-1"
        _ = try await backend.queryInterject(
            macId: item.macId, agentKey: item.agentKey, editable: true, take: true, clientMsgId: recallId
        )
        await eventually { self.store.agent(id: item.id)?.view.pendingInterject == 0 }
        let emptiedItem = try XCTUnwrap(store.agent(id: item.id))
        sharedDefaults.set([emptiedItem.id: recallId], forKey: "ah.agent.pendingRecalls")

        // Recreate AppStore against the same backend and defaults (simulating app relaunch / composer eviction).
        let relaunched = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: sharedDefaults)
        XCTAssertEqual(relaunched.interjectComposer(for: emptiedItem).pendingRecallId, recallId)

        await backend.setLink(.macOffline, for: item.macId)
        do {
            _ = try await relaunched.recallInterject(emptiedItem)
            XCTFail("Expected the retry to fail offline")
        } catch BackendError.macOffline {}
        XCTAssertEqual(relaunched.interjectComposer(for: emptiedItem).pendingRecallId, recallId)
        XCTAssertEqual(sharedDefaults.dictionary(forKey: "ah.agent.pendingRecalls")?[item.id] as? String, recallId)

        await backend.setLink(.online, for: item.macId)
        let recovered = try await relaunched.recallInterject(emptiedItem)
        XCTAssertEqual(recovered, "keep this draft")
        XCTAssertNil(relaunched.interjectComposer(for: emptiedItem).pendingRecallId)
        XCTAssertNil(sharedDefaults.dictionary(forKey: "ah.agent.pendingRecalls"))
    }
}
