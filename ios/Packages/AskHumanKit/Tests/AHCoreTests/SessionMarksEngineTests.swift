import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// Session marks and titles on the phone (docs/specs/session-marks.md §4): the table a Mac sends, the edits the phone asks
/// for, and what the phone keeps for the next launch.
final class SessionMarksEngineTests: XCTestCase {
    private func pairedWithMarks(_ h: Harness, marks: [MarkEntry] = []) async {
        h.mac.caps = Caps(newTask: false, interject: false, watch: false, sessionMarks: true)
        h.mac.marks = marks
        await h.pair()
    }

    private func entry(_ key: String, _ glyph: String, _ color: String, _ label: String = "", at: UInt64 = 1_000) -> MarkEntry {
        MarkEntry(key: key, glyph: glyph, color: color, label: label, updatedAtMs: at)
    }

    func testTheHelloAnnouncesMarksAndTheTableArrivesWithTheHandshake() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue", "web")])
        await eventually("the table") { await h.state().marks.mark(macId: h.mac.macId, agentKey: "claude:s1") != nil }
        let hello = try unwrap(h.mac.hello(of: h.phoneId))
        XCTAssertTrue(hello.sessionMarks, "the phone draws marks and edits them")
        let state = await h.state()
        XCTAssertEqual(state.marks.mark(macId: h.mac.macId, agentKey: "claude:s1"), MarkView(glyph: "F", color: "blue", label: "web"))
        XCTAssertTrue(state.macs[0].caps.sessionMarks)
    }

    func testEveryChangeOfTheMacsTableReplacesTheCopy() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue")])
        await eventually("the first table") { await h.state().marks.mark(macId: h.mac.macId, agentKey: "claude:s1") != nil }

        await h.mac.changeMarks { $0 = [self.entry("codex:s2", "i:rocket", "teal")] }
        await eventually("the new table") { await h.state().marks.mark(macId: h.mac.macId, agentKey: "codex:s2") != nil }
        let state = await h.state()
        XCTAssertNil(state.marks.mark(macId: h.mac.macId, agentKey: "claude:s1"), "a mark taken off is missing from the next table")

        await h.mac.changeMarks { $0 = [] }
        await eventually("the empty table") { await h.state().marks.isEmpty }
    }

    func testAnOldOrRepeatedTableIsDropped() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue")])
        await eventually("the table") { await h.state().marks.isEmpty == false }
        let phone = h.mac.pairedPhones[0]
        let rev = h.mac.marksRev

        await h.mac.sendDown(MarksState(rev: rev, marks: []), to: phone)
        await h.mac.sendDown(MarksState(rev: rev &- 1, marks: []), to: phone)
        try await Task.sleep(nanoseconds: 80_000_000)
        let kept = await h.state().marks.mark(macId: h.mac.macId, agentKey: "claude:s1")
        XCTAssertNotNil(kept, "a table that is not newer changes nothing")

        await h.mac.sendDown(MarksState(rev: rev + 1, marks: []), to: phone)
        await eventually("the newer table") { await h.state().marks.isEmpty }
    }

    func testAMacWithoutMarksHasNoneAndTakesNoEdit() async throws {
        let h = Harness()
        await h.pair()
        let state = await h.state()
        XCTAssertFalse(state.macs[0].caps.sessionMarks)
        XCTAssertTrue(state.marks.isEmpty)
        do {
            _ = try await h.engine.editSessionMark(macId: h.mac.macId, agentKey: "claude:s1", mark: MarkView(glyph: "F", color: "blue"))
            XCTFail("an older Mac must not be sent an edit it would drop")
        } catch {
            XCTAssertEqual(error as? BackendError, .rejected("unsupported"))
            XCTAssertEqual(h.mac.count(SessionEdit.type), 0)
        }
    }

    func testPuttingAMarkOnAsessionAsksTheMacAndTheNewTableComesBack() async throws {
        let h = Harness()
        await pairedWithMarks(h)
        await eventually("the first table") { await h.state().macs.first?.link == .online }

        let stored = try await h.engine.editSessionMark(
            macId: h.mac.macId, agentKey: "claude:s1", mark: MarkView(glyph: "F", color: "blue", label: "web")
        )
        XCTAssertEqual(stored, MarkView(glyph: "F", color: "blue", label: "web"))
        let sent = try h.mac.received(SessionEdit.type)[0].body(as: SessionEdit.self)
        XCTAssertEqual(sent.op, .setMark)
        XCTAssertEqual(sent.agentKey, "claude:s1")
        XCTAssertEqual(sent.mark, MarkView(glyph: "F", color: "blue", label: "web"))
        XCTAssertNil(sent.title)
        await eventually("the table with the mark") { await h.state().marks.mark(macId: h.mac.macId, agentKey: "claude:s1") != nil }

        let taken = try await h.engine.editSessionMark(macId: h.mac.macId, agentKey: "claude:s1", mark: nil)
        XCTAssertNil(taken)
        XCTAssertNil(try h.mac.received(SessionEdit.type)[1].body(as: SessionEdit.self).mark)
        await eventually("the table without it") { await h.state().marks.isEmpty }
    }

    func testATitleIsSentAndTheMacsAccountOfItComesBack() async throws {
        let h = Harness()
        await pairedWithMarks(h)
        await eventually("online") { await h.state().macs.first?.link == .online }
        let stored = try await h.engine.editSessionTitle(macId: h.mac.macId, agentKey: "codex:s2", title: "Release plan")
        XCTAssertEqual(stored.title, "Release plan")
        XCTAssertEqual(stored.layers.map(\.id), ["askhuman"])
        let sent = try h.mac.received(SessionEdit.type)[0].body(as: SessionEdit.self)
        XCTAssertEqual(sent.op, .setTitle)
        XCTAssertEqual(sent.title, "Release plan")
        XCTAssertNil(sent.mark)
    }

    func testAMacsRefusalComesBackInItsOwnWords() async throws {
        let h = Harness()
        await pairedWithMarks(h)
        await eventually("online") { await h.state().macs.first?.link == .online }
        h.mac.refusesSessionEdits = "the title is empty"
        do {
            _ = try await h.engine.editSessionTitle(macId: h.mac.macId, agentKey: "codex:s2", title: " ")
            XCTFail("the Mac refused")
        } catch {
            XCTAssertEqual(error as? BackendError, .rejected("the title is empty"))
        }
    }

    func testAnEditTheMacNeverAnswersTimesOutAndAMacThatGoesAwayFailsItAtOnce() async throws {
        let h = Harness()
        await pairedWithMarks(h)
        await eventually("online") { await h.state().macs.first?.link == .online }
        h.mac.answersSessionEdits = false
        let slow = Task { try await h.engine.editSessionMark(macId: h.mac.macId, agentKey: "claude:s1", mark: nil) }
        await eventually("the edit reached the Mac") { h.mac.count(SessionEdit.type) == 1 }
        await h.pass(seconds: Int(PhoneEngine.todoWriteTimeout) + 2)
        do {
            _ = try await slow.value
            XCTFail("timeout")
        } catch BackendError.timedOut {}

        let lost = Task { try await h.engine.editSessionTitle(macId: h.mac.macId, agentKey: "claude:s1", title: "x") }
        await eventually("the second edit") { h.mac.count(SessionEdit.type) == 2 }
        await h.mac.publishPresence(online: false)
        do {
            _ = try await lost.value
            XCTFail("the Mac went away")
        } catch BackendError.macOffline {}
    }

    func testTheTableIsKeptForTheNextLaunchAndTheNextTableReplacesIt() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue", "web")])
        await eventually("the table") { await h.state().marks.isEmpty == false }
        XCTAssertEqual(h.store.meta(macId: h.mac.macId).marks?.map(\.key), ["claude:s1"])

        // A new engine over the same store shows the marks before the Mac has said anything.
        await h.engine.setForeground(false)
        let engine2 = PhoneEngine(
            vault: h.vault, store: h.store, broker: h.broker.makeClient(), clock: h.clock, relay: FakeRelay(),
            config: EngineConfig(deviceName: "Test iPhone", appVersion: "1.0", bundleId: "b", pushEnv: "dev", allowPlainLoopback: false, assetDirectory: h.root.appendingPathComponent("assets2"))
        )
        await engine2.start()
        let restored = await engine2.snapshot().marks.mark(macId: h.mac.macId, agentKey: "claude:s1")
        XCTAssertEqual(restored, MarkView(glyph: "F", color: "blue", label: "web"))

        // The Mac's table after the handshake is the truth: it had taken that mark off meanwhile.
        h.mac.marks = []
        h.mac.marksRev += 1
        await engine2.setForeground(true)
        await eventually("the Mac's own table") { await engine2.snapshot().marks.isEmpty }
        XCTAssertEqual(h.store.meta(macId: h.mac.macId).marks, [], "what is kept follows the Mac")
    }

    func testTheRevisionRestartsWithEverySession() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue")])
        await eventually("the table") { await h.state().marks.isEmpty == false }
        // The Mac restarts: its numbers begin again below the ones the phone saw.
        h.mac.epoch = "restarted"
        h.mac.marksRev = 0
        h.mac.marks = [entry("codex:s2", "G", "red")]
        await h.mac.publishPresence(online: false)
        await h.mac.publishPresence(online: true)
        await eventually("the restarted Mac's table") { await h.state().marks.mark(macId: h.mac.macId, agentKey: "codex:s2") != nil }
        let state = await h.state()
        XCTAssertNil(state.marks.mark(macId: h.mac.macId, agentKey: "claude:s1"))
    }

    func testAMacThatStopsAnnouncingMarksLosesTheCopy() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue")])
        await eventually("the table") { await h.state().marks.isEmpty == false }
        // The Mac is downgraded: the next handshake says nothing of marks.
        h.mac.caps = Caps(newTask: false, interject: false, watch: false)
        h.mac.epoch = "downgraded"
        await h.mac.publishPresence(online: false)
        await h.mac.publishPresence(online: true)
        await eventually("the copy is gone") { await h.state().marks.isEmpty }
        XCTAssertNil(h.store.meta(macId: h.mac.macId).marks)
    }

    func testUnpairingTakesTheCopyAway() async throws {
        let h = Harness()
        await pairedWithMarks(h, marks: [entry("claude:s1", "F", "blue")])
        await eventually("the table") { await h.state().marks.isEmpty == false }
        await h.engine.unpair(macId: h.mac.macId)
        await eventually("no marks") { await h.state().marks.isEmpty }
        XCTAssertNil(h.store.meta(macId: h.mac.macId).marks)
    }
}
