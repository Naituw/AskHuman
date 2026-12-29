import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

final class AgentTests: XCTestCase {
    private func agentId(_ h: Harness, _ key: String) -> String { AgentItem.key(h.mac.macId, key) }

    private func resyncs(_ h: Harness, _ stream: String) -> Int {
        h.mac.received(Wire.T.resync).filter { (try? $0.body(as: Resync.self).stream) == stream }.count
    }

    // MARK: list

    func testTheAgentListArrivesWithTheHandshakeAndFollowsDeltas() async throws {
        let h = Harness()
        h.mac.agents = [
            "claude:s1": sampleAgent("claude:s1", state: "working", lastActivityAt: 1_800_000_000_000),
            "cursor:s2": sampleAgent("cursor:s2", title: "Needs an answer", state: "waiting", lastActivityAt: 1_700_000_000_000),
            "codex:s3": sampleAgent("codex:s3", state: "idle", interject: false),
        ]
        h.mac.followKeys = ["codex:s3"]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 3 }

        var agents = await h.state().agents
        XCTAssertEqual(agents.map(\.agentKey), ["cursor:s2", "claude:s1", "codex:s3"], "waiting first, then working, then idle")
        XCTAssertEqual(agents.first { $0.agentKey == "codex:s3" }?.view.followed, true, "the Mac's follow list decides")
        XCTAssertEqual(agents.first { $0.agentKey == "claude:s1" }?.view.followed, false)
        XCTAssertEqual(agents[0].macName, "Home Mac")

        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", title: "Renamed", state: "idle", interject: false), sampleAgent("pi:s4")], remove: ["cursor:s2"])
        await eventually("the delta") { await h.state().agents.contains { $0.agentKey == "pi:s4" } }
        agents = await h.state().agents
        XCTAssertEqual(Set(agents.map(\.agentKey)), ["claude:s1", "codex:s3", "pi:s4"])
        XCTAssertEqual(agents.first { $0.agentKey == "claude:s1" }?.view.title, "Renamed")
        XCTAssertEqual(resyncs(h, "agents"), 0)
    }

    func testAMissedDeltaAsksForAFreshSnapshot() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        h.mac.skipAgentsRevision()
        await h.mac.changeAgents(upsert: [sampleAgent("pi:s4")])
        await eventually("an agents resync") { self.resyncs(h, "agents") == 1 }
        await eventually("the snapshot repairs the list") { await h.state().agents.count == 2 }
    }

    func testAnOldDeltaIsDroppedWithoutAResync() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let phone = h.mac.pairedPhones[0]
        await h.mac.sendDown(AgentsDelta(rev: 1, upsert: [sampleAgent("pi:old")], remove: []), to: phone)
        try await Task.sleep(nanoseconds: 60_000_000)
        let keys = await h.state().agents.map(\.agentKey)
        XCTAssertEqual(keys, ["claude:s1"])
        XCTAssertEqual(resyncs(h, "agents"), 0)
    }

    func testAnOfflineMacHasNoAgentsAndTheyComeBack() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        await h.mac.publishPresence(online: false)
        await eventually("no agents while offline") { await h.state().agents.isEmpty }
        await h.mac.publishPresence(online: true)
        await eventually("agents are back") { await h.state().agents.count == 1 }
    }

    // MARK: follow

    func testFollowingAnAgentTellsTheMacAndShowsItsAnswer() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        try await h.engine.setFollow(macId: h.mac.macId, agentKey: "claude:s1", on: true)
        await eventually("follow.set") { h.mac.count(FollowSet.type) == 1 }
        let sent = try h.mac.received(FollowSet.type)[0].body(as: FollowSet.self)
        XCTAssertEqual(sent.agentKey, "claude:s1")
        XCTAssertTrue(sent.on)
        await eventually("follow acknowledged and persisted") {
            let state = await h.state()
            return state.agents.first?.view.followed == true
                && h.store.meta(macId: h.mac.macId).follow == ["claude:s1"]
        }
        XCTAssertEqual(h.store.meta(macId: h.mac.macId).follow, ["claude:s1"], "remembered on the phone")

        try await h.engine.setFollow(macId: h.mac.macId, agentKey: "claude:s1", on: false)
        await eventually("unfollowed") { await h.state().agents.first?.view.followed == false }
    }

    func testTheFollowLimitIsCheckedOnThePhoneFirst() async throws {
        let h = Harness()
        var agents: [String: AgentView] = [:]
        for index in 0..<6 { agents["claude:s\(index)"] = sampleAgent("claude:s\(index)", followed: index < 5) }
        h.mac.agents = agents
        h.mac.followKeys = (0..<5).map { "claude:s\($0)" }
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 6 }

        do {
            try await h.engine.setFollow(macId: h.mac.macId, agentKey: "claude:s5", on: true)
            XCTFail("the sixth follow must be refused")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "limit")
        }
        XCTAssertEqual(h.mac.count(FollowSet.type), 0, "nothing was sent")
    }

    func testARefusalOfTheMacRollsTheFollowBackAndIsReported() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        // The Mac follows five others (set on another phone): the phone does not know yet.
        h.mac.followKeys = (10..<15).map { "claude:s\($0)" }

        try await h.engine.setFollow(macId: h.mac.macId, agentKey: "claude:s1", on: true)
        await eventually("the refusal") {
            h.events.contains(.followRefused(macId: h.mac.macId, agentKey: "claude:s1"))
        }
        await eventually("not followed") { await h.state().agents.first?.view.followed == false }
    }

    func testFollowEventsReachTheUI() async throws {
        let h = Harness()
        await h.pair()
        let event = FollowEvent(agentKey: "claude:s1", kind: "done", title: "Fix flaky tests", project: "HumanInLoop", preview: "All green")
        await h.mac.sendFollowEvent(event)
        await eventually("the event") { h.events.contains(.followEvent(macId: h.mac.macId, event: event)) }
    }

    // MARK: watch

    func testAWatchShowsFramesAndStopsWhenClosed() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")

        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame?.text == "First frame" }
        var frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.phase, "working")
        XCTAssertEqual(frame.steps.first?.object, "pnpm test")
        XCTAssertEqual(frame.steps.first?.state, "running")
        XCTAssertEqual(frame.stepsOmitted, 2)
        XCTAssertEqual(frame.todos.first?.state, "inProgress")
        XCTAssertEqual(frame.activeElapsedSecs, 61)

        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 2, text: "Second frame")
        await eventually("the second frame") { await h.state().watches[id]?.frame?.text == "Second frame" }
        // An older frame (reordered) does not overwrite a newer one.
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 1, text: "Stale frame")
        try await Task.sleep(nanoseconds: 60_000_000)
        frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.text, "Second frame")

        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: false)
        await eventually("watch.close") { h.mac.watchCloses == ["claude:s1"] }
        let watching = await h.state().watches[id]
        XCTAssertNil(watching)

        // A frame already on its way is answered with a close, not shown.
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 9, text: "Late frame")
        await eventually("a second watch.close") { h.mac.watchCloses.count == 2 }
        let late = await h.state().watches[id]
        XCTAssertNil(late)
    }

    func testAWatchTheUserKeepsIsOpenedAgainAfterTheMacRestarts() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("watch.open") { h.mac.watchOpens.count == 1 }

        h.mac.epoch = "restarted"
        await h.mac.publishPresence(online: true)
        await eventually("watch.open again after the new handshake") { h.mac.watchOpens.count == 2 }
        await eventually("frames again") { await h.state().watches[self.agentId(h, "claude:s1")]?.frame != nil }
    }

    /// A Mac that restarted numbers its frames from 1 again. They are the newest, not reordered old ones: the page that was
    /// left open shows them, instead of staying as it was until it is left and opened again.
    func testTheFramesOfARestartedMacReplaceTheOnesBeforeIt() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame?.text == "First frame" }
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 2, text: "Second frame")
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 3, text: "Third frame")
        await eventually("the third frame") { await h.state().watches[id]?.frame?.text == "Third frame" }

        h.mac.epoch = "restarted"
        await h.mac.publishPresence(online: true)
        await eventually("watch.open again after the new handshake") { h.mac.watchOpens.count == 2 }
        // The restarted Mac answers the open with its first frame, numbered 1.
        await eventually("the first frame of the restarted Mac") { await h.state().watches[id]?.frame?.text == "First frame" }
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 2, text: "Second frame of the restarted Mac")
        await eventually("its second frame") { await h.state().watches[id]?.frame?.text == "Second frame of the restarted Mac" }
        // Reordered frames of the same stream are still dropped.
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 1, text: "Stale frame")
        try await Task.sleep(nanoseconds: 60_000_000)
        let kept = await h.state().watches[id]?.frame?.text
        XCTAssertEqual(kept, "Second frame of the restarted Mac")
    }

    func testTheMacClosingAWatchIsShown() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }

        await h.mac.sendWatchClosed(agentKey: "claude:s1", reason: "limit")
        await eventually("closed") { await h.state().watches[id]?.closed == "limit" }
        let kept = await h.state().watches[id]?.frame
        XCTAssertNotNil(kept, "the last frame stays on screen")
    }

    func testRevivedEndedSessionReopensWatchAndAcceptsFreshFramesWhileLimitStaysClosed() async throws {
        let h = Harness()
        h.mac.agents = [
            "claude:s1": sampleAgent("claude:s1", state: "working"),
            "codex:s2": sampleAgent("codex:s2", state: "working"),
        ]
        await h.pair()
        await eventually("both agents listed") { await h.state().agents.count == 2 }
        let id1 = agentId(h, "claude:s1")
        let id2 = agentId(h, "codex:s2")

        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await h.engine.watch(macId: h.mac.macId, agentKey: "codex:s2", open: true)
        await eventually("initial frames") {
            let watches = await h.state().watches
            return watches[id1]?.frame?.text == "First frame" && watches[id2]?.frame?.text == "First frame"
        }
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 3, text: "Before ending")
        await eventually("seq 3") { await h.state().watches[id1]?.frame?.text == "Before ending" }

        // Session 1 ends and Mac closes its watch with `"ended"`; Session 2 hits `"limit"`.
        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", state: "ended", interject: false)])
        await h.mac.sendWatchClosed(agentKey: "claude:s1", reason: "ended")
        await h.mac.sendWatchClosed(agentKey: "codex:s2", reason: "limit")
        await eventually("both closed") {
            let watches = await h.state().watches
            return watches[id1]?.closed == "ended" && watches[id2]?.closed == "limit"
        }
        let opensBeforeRevive = h.mac.watchOpens.filter { $0 == "claude:s1" }.count
        let limitOpensBefore = h.mac.watchOpens.filter { $0 == "codex:s2" }.count

        // Reviving Session 1 via `agents.delta` must reopen its watch and accept a fresh `seq: 1` frame.
        // Updating Session 2 (closed for `"limit"`) must NOT reopen it.
        await h.mac.changeAgents(upsert: [
            sampleAgent("claude:s1", title: "Revived", state: "working"),
            sampleAgent("codex:s2", title: "Still limited", state: "working"),
        ])
        await eventually("revived watch reopened") {
            h.mac.watchOpens.filter { $0 == "claude:s1" }.count == opensBeforeRevive + 1
        }
        await eventually("fresh seq 1 frame accepted after reopen") {
            let watch = await h.state().watches[id1]
            return watch?.closed == nil && watch?.seq == 1 && watch?.frame?.text == "First frame"
        }
        try await Task.sleep(nanoseconds: 60_000_000)
        XCTAssertEqual(h.mac.watchOpens.filter { $0 == "codex:s2" }.count, limitOpensBefore, "limit-closed watch must not reopen")
        let limitedClosed = await h.state().watches[id2]?.closed
        XCTAssertEqual(limitedClosed, "limit")

        // Same check across an `agents.snapshot` resync: `"ended"` revives, `"limit"` stays closed.
        await h.mac.sendWatchClosed(agentKey: "claude:s1", reason: "ended")
        await eventually("closed again") { await h.state().watches[id1]?.closed == "ended" }
        await h.mac.sendAgentsSnapshot(to: h.phoneId)
        await eventually("revived watch reopened on snapshot") {
            h.mac.watchOpens.filter { $0 == "claude:s1" }.count == opensBeforeRevive + 2
        }
        await eventually("snapshot reopen clears closed and accepts seq 1") {
            let watch = await h.state().watches[id1]
            return watch?.closed == nil && watch?.seq == 1 && watch?.frame?.text == "First frame"
        }
        XCTAssertEqual(h.mac.watchOpens.filter { $0 == "codex:s2" }.count, limitOpensBefore, "snapshot must not reopen limit-closed watch")
    }

    func testEndedSessionIdleUnsupportedRefusalMapsToEnded() {
        func makeItem(state: String, reason: String?) -> AgentItem {
            var view = sampleAgent("claude:s1", state: state, interject: false)
            view.canInterject = CanInterject(ok: false, reason: reason)
            return AgentItem(macId: "mac-1", macName: "Mac", view: view)
        }
        XCTAssertEqual(makeItem(state: "ended", reason: "idleUnsupported").unavailableInterjectReason, "ended")
        XCTAssertEqual(makeItem(state: "idle", reason: "idleUnsupported").unavailableInterjectReason, "idleUnsupported")
        XCTAssertEqual(makeItem(state: "ended", reason: nil).unavailableInterjectReason, "ended")
        XCTAssertEqual(makeItem(state: "idle", reason: nil).unavailableInterjectReason, "notWorking")
        XCTAssertEqual(makeItem(state: "ended", reason: "nativeUnavailable").unavailableInterjectReason, "nativeUnavailable")
    }

    // MARK: lean frames

    func testTheHelloSaysThatThePhoneMergesLeanWatchFrames() async throws {
        let h = Harness()
        await h.pair()
        let hello = try h.mac.received(Wire.T.hello)[0].body(as: Hello.self)
        XCTAssertTrue(hello.leanWatch)
    }

    func testTheHelloAsksForTheLeanAgentListAndForCompression() async throws {
        let h = Harness()
        await h.pair()
        let hello = try h.mac.received(Wire.T.hello)[0].body(as: Hello.self)
        XCTAssertTrue(hello.leanAgents)
        XCTAssertTrue(hello.compression)
        XCTAssertEqual(h.mac.hello(of: h.phoneId)?.compression, true, "the Mac keeps the latest hello of the phone")
    }

    func testALeanFrameTakesItsWordsFromTheFrameThatCarriedThem() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }

        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 2, latest: TestMac.words("r1", "Words one"))
        await eventually("the words") { await h.state().watches[id]?.frame?.latestText?.text == "Words one" }
        var frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertNil(frame.text, "a lean frame has no legacy text")
        XCTAssertTrue(frame.supportsLatestText)

        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 3, latest: TestMac.sameWords("r1"), todo: "Fix the test")
        await eventually("the plan of the second frame") { await h.state().watches[id]?.frame?.todos.first?.content == "Fix the test" }
        frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.latestText?.text, "Words one", "the words of the frame before")
        XCTAssertEqual(frame.latestText?.revision, "r1")
        XCTAssertNil(frame.latestReference, "the reference is resolved before anything else sees the frame")
        XCTAssertEqual(h.mac.watchOpens.count, 1, "nothing was missing")
    }

    func testWordsThatAreNotHeldAreAskedForWhileTheRestOfTheFrameIsShown() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }
        h.mac.ignoreWatchOpen = true
        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 2, latest: TestMac.words("r1", "Words one"))
        await eventually("the words") { await h.state().watches[id]?.frame?.latestText?.text == "Words one" }

        // The frame that carried r2 was lost on the way.
        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 4, latest: TestMac.sameWords("r2"), title: "Renamed")
        await eventually("the rest of the frame") { await h.state().watches[id]?.frame?.title == "Renamed" }
        await eventually("the words are asked for") { h.mac.watchOpens.count == 2 }
        var frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertNil(frame.latestText, "words that are not held are not guessed")
        XCTAssertTrue(frame.supportsLatestText, "and it is still a Mac that has them: the view keeps what it shows")

        // The Mac answers with the words in full, and later frames refer to them.
        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 5, latest: TestMac.words("r2", "Words two"), title: "Renamed")
        await eventually("the words in full") { await h.state().watches[id]?.frame?.latestText?.text == "Words two" }
        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 6, latest: TestMac.sameWords("r2"), title: "Again")
        await eventually("a reference to them") { await h.state().watches[id]?.frame?.title == "Again" }
        frame = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(frame.latestText?.text, "Words two")
        XCTAssertEqual(h.mac.watchOpens.count, 2, "asked for once")
    }

    func testWordsAreHeldAcrossAFrameThatHasNone() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }
        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 2, latest: TestMac.words("r1", "Words one"))
        await eventually("the words") { await h.state().watches[id]?.frame?.latestText?.text == "Words one" }

        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 3, latest: .null, title: "Buffering")
        await eventually("the frame without words") { await h.state().watches[id]?.frame?.title == "Buffering" }
        let empty = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertNil(empty.latestText)
        XCTAssertTrue(empty.supportsLatestText)

        await h.mac.sendLeanWatchFrame(agentKey: "claude:s1", seq: 4, latest: TestMac.sameWords("r1"), title: "Back")
        await eventually("the reference") { await h.state().watches[id]?.frame?.title == "Back" }
        let back = try unwrap(await h.state().watches[id]?.frame)
        XCTAssertEqual(back.latestText?.text, "Words one")
        XCTAssertEqual(h.mac.watchOpens.count, 1)
    }

    // MARK: the watchdog of the live views

    private func liveNotes() -> [String] {
        Diagnostics.shared.entries().filter { $0.category == "live" }.map(\.text)
    }

    func testAViewThatGetsNoFirstFrameIsAskedForAgainOnceAMinuteAtMost() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.ignoreWatchOpen = true
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        let notes = liveNotes().count
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("watch.open") { h.mac.watchOpens.count == 1 }

        await h.pass(seconds: 4)
        XCTAssertEqual(h.mac.watchOpens.count, 1, "the first frame is given a few seconds")
        await h.advance(until: { h.mac.watchOpens.count == 2 }, limit: 10, "the watchdog asks again")
        await h.pass(seconds: 50)
        XCTAssertEqual(h.mac.watchOpens.count, 2, "once a minute at most")
        await h.advance(until: { h.mac.watchOpens.count == 3 }, limit: 30, "and again a minute later")

        // The Mac answers at last, and the answer is told apart from an ordinary frame in the log.
        h.mac.ignoreWatchOpen = false
        await h.advance(until: { h.mac.watchOpens.count == 4 }, limit: 70, "the next question")
        await eventually("the first frame") { await h.state().watches[id]?.frame?.text == "First frame" }
        let fresh = Array(liveNotes().dropFirst(notes))
        XCTAssertEqual(fresh.filter { $0.contains("asked for again: no first frame") }.count, 3, "\(fresh)")
        XCTAssertEqual(fresh.filter { $0.contains("had news") }.count, 1, "\(fresh)")
    }

    func testAViewWhoseAgentChangedWithoutAFrameIsAskedForAgain() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }
        let notes = liveNotes().count

        h.mac.ignoreWatchOpen = true
        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", title: "Renamed")])
        await h.pass(seconds: 19)
        XCTAssertEqual(h.mac.watchOpens.count, 1, "a frame is given a while to come")
        await h.advance(until: { h.mac.watchOpens.count == 2 }, limit: 10, "the watchdog asks again")
        await h.pass(seconds: 5)
        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", title: "Renamed again")])
        await h.pass(seconds: 50)
        XCTAssertEqual(h.mac.watchOpens.count, 2, "once a minute at most")
        await h.advance(until: { h.mac.watchOpens.count == 3 }, limit: 30, "and again when the minute is over")
        let fresh = Array(liveNotes().dropFirst(notes))
        XCTAssertEqual(fresh.filter { $0.contains("asked for again: the Agent changed") }.count, 2, "\(fresh)")
    }

    func testAViewThatKeepsGettingFramesOrWhoseAgentIsQuietIsLeftAlone() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let id = agentId(h, "claude:s1")
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("the first frame") { await h.state().watches[id]?.frame != nil }
        await h.pass(seconds: 100)
        XCTAssertEqual(h.mac.watchOpens.count, 1, "a quiet Agent has nothing to send")

        // A change that does come with its frame, a few seconds later, is not a stream that broke.
        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", title: "Renamed")])
        await h.pass(seconds: 3)
        await h.mac.sendWatchFrame(agentKey: "claude:s1", seq: 2, text: "Second frame")
        await eventually("the second frame") { await h.state().watches[id]?.frame?.text == "Second frame" }
        await h.pass(seconds: 100)
        XCTAssertEqual(h.mac.watchOpens.count, 1)

        // Neither is a change of the list that no frame shows (a follow, a queued message).
        await h.mac.changeAgents(upsert: [sampleAgent("claude:s1", title: "Renamed", followed: true, pending: 1)])
        await h.pass(seconds: 100)
        XCTAssertEqual(h.mac.watchOpens.count, 1)
    }

    func testAViewThatWasClosedIsNotAskedForAgain() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.ignoreWatchOpen = true
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: true)
        await eventually("watch.open") { h.mac.watchOpens.count == 1 }
        await h.engine.watch(macId: h.mac.macId, agentKey: "claude:s1", open: false)
        await h.pass(seconds: 100)
        XCTAssertEqual(h.mac.watchOpens.count, 1)
    }

    // MARK: interjections

    func testAnIdleDesktopChatAcceptsAMessageWithFilesAndNoPendingQueue() async throws {
        let h = Harness()
        h.mac.agents = ["codex:desktop": sampleAgent("codex:desktop", state: "idle", interject: true)]
        h.mac.interjectReply = ("delivered", nil, 0)
        await h.pair()
        await eventually("the idle Desktop chat") { await h.state().agents.first?.view.canInterject.ok == true }
        let source = UploadSource(name: "note.txt", mime: "text/plain", data: Data("note".utf8), isImage: false)
        let result = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "codex:desktop", text: "Continue", files: [source], clientMsgId: "desktop-message", progress: { _ in }
        )
        XCTAssertEqual(result, InterjectOutcome(status: "delivered", pending: 0))
        let sent = try h.mac.received(InterjectSend.type)[0].body(as: InterjectSend.self)
        XCTAssertEqual(sent.clientMsgId, "desktop-message")
        XCTAssertEqual(sent.agentKey, "codex:desktop")
        XCTAssertEqual(sent.text, "Continue")
        XCTAssertEqual(sent.files.count, 1)
    }

    func testAnInterjectionIsAcknowledgedAsQueued() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        let outcome = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "claude:s1", text: "Also run the linter", files: [], clientMsgId: nil, progress: { _ in }
        )
        XCTAssertEqual(outcome, InterjectOutcome(status: "queued", pending: 1))
        let sent = try h.mac.received(InterjectSend.type)[0].body(as: InterjectSend.self)
        XCTAssertEqual(sent.text, "Also run the linter")
        XCTAssertEqual(sent.agentKey, "claude:s1")
        XCTAssertTrue(sent.files.isEmpty)
    }

    func testARefusedInterjectionSaysWhy() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.interjectReply = ("rejected", "notWorking", 0)
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        do {
            _ = try await h.engine.sendInterject(
                macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [], clientMsgId: nil, progress: { _ in }
            )
            XCTFail("the Mac refused")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "notWorking")
        }
    }

    func testInterjectionRetryAfterAckTimeoutReusesTheUpload() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.interjectReply = nil
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        let uploadId = Bytes.newId()
        let source = UploadSource(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, draftAttachmentId: uploadId)
        let finished = DoneFlag()
        let outcome = Task {
            defer { finished.set() }
            return try await h.engine.sendInterject(
                macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "fixed-id", progress: { _ in }
            )
        }
        await eventually("interject.send") { h.mac.count(InterjectSend.type) == 1 }
        await h.advance(until: { finished.value }, "the ack timeout")
        do {
            _ = try await outcome.value
            XCTFail("no answer, no outcome")
        } catch BackendError.timedOut {}

        h.mac.interjectReply = ("queued", nil, 1)
        let progress = ProgressLog()
        let retried = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "fixed-id",
            progress: { progress.add($0) }
        )
        XCTAssertEqual(progress.values, [1])
        XCTAssertEqual(retried.status, "queued")
        let sends = try h.mac.received(InterjectSend.type).map { try $0.body(as: InterjectSend.self) }
        XCTAssertEqual(sends.map(\.clientMsgId), ["fixed-id", "fixed-id"])
        XCTAssertEqual(sends.map(\.files), [[uploadId], [uploadId]])
        XCTAssertEqual(h.mac.count(UploadBegin.type), 1)
        XCTAssertEqual(h.mac.count(UploadChunk.type), 1)
    }

    func testStaleInterjectionUploadCacheRevalidatesBeforeRetry() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.interjectReply = nil
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        let uploadId = Bytes.newId()
        let source = UploadSource(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, draftAttachmentId: uploadId)
        let finished = DoneFlag()
        let first = Task {
            defer { finished.set() }
            return try await h.engine.sendInterject(
                macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "stale-id", progress: { _ in }
            )
        }
        await eventually("interject.send") { h.mac.count(InterjectSend.type) == 1 }
        await h.advance(until: { finished.value }, "the ack timeout")
        do {
            _ = try await first.value
            XCTFail("expected timeout")
        } catch BackendError.timedOut {}

        // Advance past the 25-minute local upload cache TTL so retry revalidates with the Mac.
        await h.clock.advance(by: PhoneEngine.interjectUploadCacheTTL + 1)
        h.mac.interjectReply = ("queued", nil, 1)
        let retried = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "stale-id", progress: { _ in }
        )
        XCTAssertEqual(retried.status, "queued")
        XCTAssertEqual(h.mac.count(UploadBegin.type), 2)
    }

    func testStaleInterjectionUploadFallsThroughLegacyInternalErrorToReplay() async throws {
        for reason in ["internal", "invalid"] {
            let h = Harness()
            h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
            h.mac.interjectReply = nil
            await h.pair()
            await eventually("the Agent list") { await h.state().agents.count == 1 }

            let uploadId = Bytes.newId()
            let source = UploadSource(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, draftAttachmentId: uploadId)
            let finished = DoneFlag()
            let first = Task {
                defer { finished.set() }
                return try await h.engine.sendInterject(
                    macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "legacy-id", progress: { _ in }
                )
            }
            await eventually("interject.send") { h.mac.count(InterjectSend.type) == 1 }
            await h.advance(until: { finished.value }, "the ack timeout")
            do {
                _ = try await first.value
                XCTFail("expected timeout")
            } catch BackendError.timedOut {}

            // Older Macs reject consumed paths with "internal"; newer Macs reject modified consumed files with "invalid".
            await h.clock.advance(by: PhoneEngine.interjectUploadCacheTTL + 1)
            h.mac.uploadError = reason
            h.mac.interjectReply = ("queued", nil, 1)
            let retried = try await h.engine.sendInterject(
                macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "legacy-id", progress: { _ in }
            )
            XCTAssertEqual(retried.status, "queued")
            XCTAssertEqual(h.mac.count(UploadBegin.type), 2)
            XCTAssertEqual(h.mac.count(InterjectSend.type), 2)
        }
    }

    func testAttachmentRejectionClearsTheInterjectionUpload() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        h.mac.interjectReply = ("rejected", "attachment", 0)
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        let uploadId = Bytes.newId()
        let source = UploadSource(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, draftAttachmentId: uploadId)
        do {
            _ = try await h.engine.sendInterject(
                macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "first-id", progress: { _ in }
            )
            XCTFail("the Mac refused the attachment")
        } catch BackendError.rejected("attachment") {}
        await eventually("upload.cancel sent") { h.mac.count(UploadCancel.type) == 1 }

        h.mac.interjectReply = ("queued", nil, 1)
        let retry = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "claude:s1", text: "Hello", files: [source], clientMsgId: "second-id", progress: { _ in }
        )
        XCTAssertEqual(retry.status, "queued")
        XCTAssertEqual(h.mac.count(UploadBegin.type), 2)
    }

    func testFilesForAnAgentTravelInTheAgentScope() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }

        let data = Data("log line\n".utf8)
        let source = UploadSource(name: "build.log", mime: "text/plain", data: data, isImage: false)
        let progress = ProgressLog()
        _ = try await h.engine.sendInterject(
            macId: h.mac.macId, agentKey: "claude:s1", text: "See the log", files: [source], clientMsgId: nil,
            progress: { progress.add($0) }
        )
        let begin = try h.mac.received(UploadBegin.type)[0].body(as: UploadBegin.self)
        XCTAssertEqual(begin.scope.agentKey, "claude:s1")
        XCTAssertNil(begin.scope.requestId)
        let sent = try h.mac.received(InterjectSend.type)[0].body(as: InterjectSend.self)
        XCTAssertEqual(sent.files, [begin.uploadId])
        XCTAssertEqual(h.mac.uploaded(begin.uploadId)?.data, data)
        XCTAssertEqual(progress.values.last, 1)
    }

    @MainActor
    private func recallFixture(atomic: Bool, dropReplies: Int = 0) async throws -> (Harness, AppStore, AgentItem) {
        let h = Harness()
        h.mac.supportsAtomicRecall = atomic
        h.mac.dropInterjectReplies = dropReplies
        h.mac.interjectQueue = ["First"]
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1", pending: 1)]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let agents = await h.state().agents
        let defaults = UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!
        let store = AppStore(backend: h.engine, drafts: MemoryDraftStore(), defaults: defaults)
        return (h, store, try XCTUnwrap(agents.first))
    }

    func testClearResetsCachedQueueCountsWithoutAnAgentDelta() async throws {
        let h = Harness()
        var agent = sampleAgent(pending: 1)
        agent.editableInterject = 1
        h.mac.agents = [agent.key: agent]
        h.mac.interjectQueue = ["First"]
        await h.pair()
        await eventually("the queued message") { await h.state().agents.first?.view.pendingInterject == 1 }

        _ = try await h.engine.clearInterject(macId: h.mac.macId, agentKey: agent.key)
        let view = await h.state().agents.first?.view
        XCTAssertEqual(view?.pendingInterject, 0)
        XCTAssertEqual(view?.editableInterject, 0, "clear omits the editable count")
    }

    @MainActor
    func testAtomicRecallUpdatesCachedQueueCountsWithoutAnAgentDelta() async throws {
        let (h, _, item) = try await recallFixture(atomic: true)
        let info = try await h.engine.queryInterject(macId: item.macId, agentKey: item.agentKey, editable: true, take: true)
        XCTAssertEqual(info.text, "First")
        let view = await h.state().agents.first?.view
        XCTAssertEqual(view?.pendingInterject, 0)
        XCTAssertEqual(view?.editableInterject, 0, "the reply supplied a count missing from the snapshot")
    }

    @MainActor
    func testStoreRecallRejectsLegacyMacWithoutClearing() async throws {
        let (h, store, item) = try await recallFixture(atomic: false)
        do {
            _ = try await store.recallInterject(item)
            XCTFail("Legacy recall cannot safely withdraw text")
        } catch BackendError.rejected(let reason) {
            XCTAssertEqual(reason, "unsupported")
        }
        XCTAssertNil(store.interjectComposer(for: item).pendingRecallId)
        XCTAssertEqual(h.mac.count(InterjectClear.type), 0)
        XCTAssertEqual(h.mac.lock.withLock { h.mac.interjectQueue }, ["First"])
    }

    @MainActor
    func testDisconnectAfterTheMacTakesTheDraftKeepsTheRecallId() async throws {
        let (h, store, item) = try await recallFixture(atomic: true, dropReplies: 1)
        defer { store.dismissPendingRecall(item) }
        let composer = store.interjectComposer(for: item)
        let recall = Task { try await store.recallInterject(item) }
        await eventually("the Mac took the text") { h.mac.lock.withLock { h.mac.interjectQueue.isEmpty } }
        await eventually("waiting for the reply") { await h.engine.interjectStateByIdBoxes.values.first?.waiter != nil }
        let id = try XCTUnwrap(composer.pendingRecallId)
        await h.mac.publishPresence(online: false)
        do {
            _ = try await recall.value
            XCTFail("Expected a lost reply")
        } catch BackendError.timedOut {}
        XCTAssertEqual(composer.pendingRecallId, id)
    }

    @MainActor
    func testLostRecallReplyReplaysTheOriginalDraftAfterTimeout() async throws {
        let (h, store, item) = try await recallFixture(atomic: true, dropReplies: 1)
        let composer = store.interjectComposer(for: item)
        let finished = DoneFlag()
        let first = Task {
            defer { finished.set() }
            return try await store.recallInterject(item)
        }
        await eventually("the Mac took the text") { h.mac.lock.withLock { h.mac.interjectQueue.isEmpty } }
        await h.advance(until: { finished.value }, "recall timeout")
        do {
            _ = try await first.value
            XCTFail("Expected the lost reply to time out")
        } catch BackendError.timedOut {}
        let id = try XCTUnwrap(composer.pendingRecallId)
        XCTAssertFalse(composer.isRecalling)
        let text = try await store.recallInterject(item)
        XCTAssertEqual(text, "First")
        XCTAssertNil(composer.pendingRecallId)
        XCTAssertFalse(composer.isRecalling)
        let queries = try h.mac.received(InterjectQuery.type).map { try $0.body(as: InterjectQuery.self) }
        let query = InterjectQuery(agentKey: item.agentKey, editable: true, take: true, clientMsgId: id)
        XCTAssertEqual(queries, [query, query])
        let empty = try await store.recallInterject(item)
        XCTAssertEqual(empty, "")
        XCTAssertEqual(h.mac.count(InterjectClear.type), 0)
    }

    func testOverlappingQueriesRouteReversedRepliesById() async throws {
        let h = Harness()
        h.mac.supportsAtomicRecall = true
        h.mac.dropInterjectReplies = 2
        let key = "claude:s1"
        h.mac.agents = [key: sampleAgent(key)]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        let first = Task { try await h.engine.queryInterject(macId: h.mac.macId, agentKey: key, editable: true, take: false, clientMsgId: "a") }
        await eventually("first query") { h.mac.count(InterjectQuery.type) == 1 }
        let second = Task { try await h.engine.queryInterject(macId: h.mac.macId, agentKey: key, editable: true, take: false, clientMsgId: "b") }
        await eventually("second query") { h.mac.count(InterjectQuery.type) == 2 }
        for id in ["stale", "b", "a"] {
            await h.engine.onInterjectState(h.mac.macId, InterjectState(agentKey: key, pending: 1, text: id, clientMsgId: id))
        }
        let a = try await first.value
        let b = try await second.value
        XCTAssertEqual(a.text, "a")
        XCTAssertEqual(b.text, "b")
        let byId = await h.engine.interjectStateByIdBoxes.isEmpty
        let byAgent = await h.engine.interjectStateBoxes.isEmpty
        XCTAssertTrue(byId && byAgent)
    }

    func testRecallingTakesTheWaitingTextBackAndClearsIt() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        _ = try await h.engine.sendInterject(macId: h.mac.macId, agentKey: "claude:s1", text: "First", files: [], clientMsgId: nil, progress: { _ in })

        let info = try await h.engine.queryInterject(macId: h.mac.macId, agentKey: "claude:s1")
        XCTAssertEqual(info, InterjectInfo(pending: 1, text: "First"))
        let left = try await h.engine.clearInterject(macId: h.mac.macId, agentKey: "claude:s1")
        XCTAssertEqual(left, 0)
        let after = try await h.engine.queryInterject(macId: h.mac.macId, agentKey: "claude:s1")
        XCTAssertEqual(after.pending, 0)
    }

    func testAnOfflineMacFailsInterjectionsRightAway() async throws {
        let h = Harness()
        h.mac.agents = ["claude:s1": sampleAgent("claude:s1")]
        await h.pair()
        await eventually("the Agent list") { await h.state().agents.count == 1 }
        await h.mac.publishPresence(online: false)
        await eventually("offline") { await h.state().macs.first?.link == .macOffline }
        do {
            _ = try await h.engine.sendInterject(macId: h.mac.macId, agentKey: "claude:s1", text: "x", files: [], clientMsgId: nil, progress: { _ in })
            XCTFail("offline")
        } catch BackendError.macOffline {}
    }

    func testTheMacReadingTheMessagesIsAnEvent() async throws {
        let h = Harness()
        await h.pair()
        await h.mac.sendInterjectConsumed(agentKey: "claude:s1")
        await eventually("consumed") { h.events.contains(.interjectConsumed(macId: h.mac.macId, agentKey: "claude:s1")) }
    }

    // MARK: tasks

    func testTheChoicesOfAMacAreLoadedOnRequest() async throws {
        let h = Harness()
        h.mac.todos = [TodoOption(id: "t1", text: "Write the docs", auto: false, attachments: 0)]
        await h.pair()

        await h.engine.loadTaskOptions(macId: h.mac.macId)
        await eventually("options") {
            if case .ready(let options)? = await h.state().taskOptions[h.mac.macId] { return options.workspaces.count == 1 }
            return false
        }
        await h.engine.loadTaskTodos(macId: h.mac.macId, workspaceId: "ws1")
        await eventually("todos") { await h.state().todos(macId: h.mac.macId, workspaceId: "ws1")?.first?.id == "t1" }
    }

    func testChoicesThatNeverComeAreReportedAsATimeout() async throws {
        let h = Harness()
        await h.pair()
        h.mac.ignoreTaskOptions = true
        await h.engine.loadTaskOptions(macId: h.mac.macId)
        await h.advance(until: {
            if case .failed? = await h.state().taskOptions[h.mac.macId] { return true }
            return false
        }, "the options timeout")
    }

    func testATaskGoesFromAcceptedToWatching() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil), ("launching", nil, nil), ("launched", nil, nil), ("watching", nil, "claude:new1")]
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code", permission: "default", text: "Fix the build")

        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("watching") { await h.state().tasks.first?.stage == "watching" }
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(task.id, id)
        XCTAssertEqual(task.agentKey, "claude:new1")
        XCTAssertNil(task.launchLocation, "an older Mac did not report its route")
        XCTAssertTrue(task.isFinal)
        let create = try h.mac.received(TaskCreate.type)[0].body(as: TaskCreate.self)
        XCTAssertEqual(create.clientMsgId, id)
        XCTAssertEqual(create.workspaceId, "ws1")
        XCTAssertEqual(create.agentKind, "claude")
        XCTAssertEqual(create.permission, "default")
        XCTAssertEqual(create.text, "Fix the build")
        XCTAssertNil(create.todoId)
    }

    func testLaunchLocationUsesTheReportedRouteForEveryAgent() {
        let apps: [String: TaskLaunchLocation] = [
            "codex": .codexDesktop, "cursor": .cursorAgents,
            "antigravity": .antigravityApp, "dsh": .connectedHarness
        ]
        for (kind, location) in apps {
            XCTAssertEqual(TaskLaunchLocation(target: "desktop", agentKind: kind), location)
        }
        for kind in Array(apps.keys) + ["claude", "grok", "pi"] {
            XCTAssertEqual(TaskLaunchLocation(target: "terminal", agentKind: kind), .terminal)
        }
        XCTAssertNil(TaskLaunchLocation(target: "desktop", agentKind: "future"))
        XCTAssertNil(TaskLaunchLocation(target: "future", agentKind: "codex"))
    }

    func testTaskLocationFollowsTheMacThroughTimeoutAndReplay() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil)]
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "codex", agentLabel: "Codex", permission: "default", text: "Go")
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("accepted") { await h.state().tasks.first?.stage == "accepted" }
        let accepted = try unwrap(await h.state().tasks.first)
        XCTAssertNil(accepted.launchLocation)
        await h.mac.sendTaskStatus(id, stage: "launching", launchTarget: "desktop")
        await eventually("the Mac chose Codex Desktop") { await h.state().tasks.first?.launchLocation == .codexDesktop }
        await h.mac.sendTaskStatus(id, stage: "unmatched")
        await eventually("timed out") { await h.state().tasks.first?.stage == "unmatched" }
        let timedOut = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(timedOut.launchLocation, .codexDesktop)

        let other = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await h.mac.sendTaskStatus(other, stage: "launched", launchTarget: "terminal")
        await eventually("a replay can be the first status with a route") {
            await h.state().tasks.first?.launchLocation == .terminal
        }
    }

    func testALateEarlierStageDoesNotUndoProgress() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil), ("launched", nil, nil)]
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code", permission: "default", text: "Go")
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("launched") { await h.state().tasks.first?.stage == "launched" }

        await h.mac.sendTaskStatus(id, stage: "accepted")
        try await Task.sleep(nanoseconds: 60_000_000)
        let stage = await h.state().tasks.first?.stage
        XCTAssertEqual(stage, "launched")
        await h.mac.sendTaskStatus(id, stage: "unmatched")
        await eventually("unmatched is final") { await h.state().tasks.first?.stage == "unmatched" }
    }

    func testAFailedTaskKeepsTheReason() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil), ("failed", "noTerminal", nil)]
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code", permission: "default", text: "Go")
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("failed") { await h.state().tasks.first?.stage == "failed" }
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(task.reason, "noTerminal")
        XCTAssertFalse(task.canRetry, "a refusal is final: the form is sent again as a new task")
    }

    func testATaskTheMacNeverAcceptsCanBeSentAgainUnderTheSameId() async throws {
        let h = Harness()
        h.mac.ignoreTasks = true
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "codex", agentLabel: "Codex", permission: "yolo", speed: .fast, text: "Go")
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("task.create") { h.mac.count(TaskCreate.type) == 1 }
        await h.advance(until: { await h.state().tasks.first?.stage == "failed" }, "the accept timeout")
        var task = try unwrap(await h.state().tasks.first)
        XCTAssertEqual(task.reason, "connection")
        XCTAssertTrue(task.canRetry)

        h.mac.ignoreTasks = false
        try await h.engine.retryTask(id: id)
        await eventually("launched") { await h.state().tasks.first?.stage == "launched" }
        let ids = try h.mac.received(TaskCreate.type).map { try $0.body(as: TaskCreate.self).clientMsgId }
        XCTAssertEqual(ids, [id, id])
        let speeds = try h.mac.received(TaskCreate.type).map { try $0.body(as: TaskCreate.self).speed }
        XCTAssertEqual(speeds, [.fast, .fast])
        XCTAssertEqual(task.speed, .fast)
        task = try unwrap(await h.state().tasks.first)
        XCTAssertNil(task.reason)
    }

    func testATaskInProgressIsMarkedLostWhenTheMacGoesAway() async throws {
        let h = Harness()
        h.mac.taskScript = [("accepted", nil, nil)]
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code", permission: "default", text: "Go")
        _ = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("accepted") { await h.state().tasks.first?.stage == "accepted" }

        await h.mac.publishPresence(online: false)
        await eventually("lost") { await h.state().tasks.first?.stage == "lost" }
        let task = try unwrap(await h.state().tasks.first)
        XCTAssertTrue(task.canRetry)
        XCTAssertFalse(task.isActive)
    }

    func testDismissingATaskForgetsIt() async throws {
        let h = Harness()
        await h.pair()
        let draft = TaskDraft(workspaceId: "ws1", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code", permission: "default", text: "Go")
        let id = try await h.engine.createTask(macId: h.mac.macId, draft: draft)
        await eventually("launched") { await h.state().tasks.first?.stage == "launched" }
        await h.engine.dismissTask(id: id)
        let tasks = await h.state().tasks
        XCTAssertTrue(tasks.isEmpty)
    }

    // MARK: slot

    func testTakingOverQuestionsAsksTheMacAndShowsTheNewState() async throws {
        let h = Harness()
        h.mac.slotActive = false
        await h.pair()
        await eventually("the slot state") { await h.state().macs.first?.slot?.active == false }

        try await h.engine.takeSlot(macId: h.mac.macId)
        await eventually("slot.take") { h.mac.count(SlotTake.type) == 1 }
        await eventually("active") { await h.state().macs.first?.slot?.active == true }
    }

    func testPullToRefreshResyncsAgentsSnapshot() async throws {
        let h = Harness()
        h.mac.agents["claude:a"] = sampleAgent("claude:a", title: "Initial session")
        await h.pair()
        await eventually("initial agent") { await h.state().agents.map(\.agentKey) == ["claude:a"] }

        // A second session exists on the Mac whose delta never reached the phone.
        h.mac.setAgentSilently(sampleAgent("cursor:b", title: "Missed session"))
        await h.engine.refresh()

        await eventually("both resync streams") {
            let streams = Set((try? h.mac.received(Resync.type).map { try $0.body(as: Resync.self).stream }) ?? [])
            return streams.contains("inbox") && streams.contains("agents")
        }
        await eventually("refreshed agents snapshot") {
            Set(await h.state().agents.map(\.agentKey)) == Set(["claude:a", "cursor:b"])
        }
    }
}

final class DoneFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false
    var value: Bool { lock.withLock { flag } }
    func set() { lock.withLock { flag = true } }
}

final class ProgressLog: @unchecked Sendable {
    private let lock = NSLock()
    private var log: [Double] = []
    var values: [Double] { lock.withLock { log } }
    func add(_ value: Double) { lock.withLock { log.append(value) } }
}
