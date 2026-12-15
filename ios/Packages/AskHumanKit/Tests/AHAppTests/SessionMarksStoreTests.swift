import XCTest
import AHProtocol
import AHStore
import AHMock
@testable import AHCore

/// The marks and titles of sessions as the screens use them (docs/specs/session-marks.md §6), over the mock backend: what a
/// row shows, what the editor starts from, what an edit changes and why a Mac cannot be edited.
@MainActor
final class SessionMarksStoreTests: XCTestCase {
    private var backend: MockBackend!
    private var store: AppStore!
    private let home = MockData.homeMacId
    private let office = MockData.officeMacId

    private func make(_ scenario: MockBackend.Scenario = .marks) async {
        backend = MockBackend(scenario: scenario, latency: 0)
        let defaults = UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        await store.start()
        await eventually("first state") { self.store.state.foreground && !self.store.state.agents.isEmpty }
    }

    private func agent(_ macId: String, _ key: String) throws -> AgentItem {
        try XCTUnwrap(store.state.agent(macId: macId, agentKey: key), "\(key) is not listed")
    }

    // MARK: what the rows show

    func testTheMarksOfTheScenarioReachTheRowsOfTheirSessions() async throws {
        await make()
        XCTAssertEqual(
            store.mark(of: try agent(home, MockData.workingAgentKey)), MarkView(glyph: "T", color: "green", label: "tests")
        )
        XCTAssertEqual(store.mark(of: try agent(home, MockData.waitingAgentKey)), MarkView(glyph: "i:rocket", color: "orange"))
        XCTAssertEqual(store.mark(of: try agent(office, MockData.officeAgentKey))?.label, "migration")
    }

    func testTheSameKeyOnAnotherMacIsAnotherSession() async throws {
        await make()
        XCTAssertNil(store.mark(macId: office, agentKey: MockData.workingAgentKey), "the table of one Mac says nothing of another's")
        XCTAssertNil(store.mark(macId: home, agentKey: nil))
    }

    func testAMacThatDoesNotMarkShowsNoMarks() async throws {
        await make(.demo)
        for item in store.state.agents { XCTAssertNil(store.mark(of: item)) }
    }

    // MARK: what the editor starts from

    func testTheEditorStartsFromTheMarkOfTheSession() async throws {
        await make()
        let context = store.markEditorContext(macId: home, agentKey: MockData.workingAgentKey)
        XCTAssertEqual(context.current, MarkView(glyph: "T", color: "green", label: "tests"))
        XCTAssertFalse(context.common.contains(context.current!), "the session's own mark is not offered as a common one")
    }

    func testASessionWithoutAMarkIsOfferedAColourNoSessionOfTheMacUses() async throws {
        await make()
        let context = store.markEditorContext(macId: home, agentKey: "claude:somebody-else")
        XCTAssertNil(context.current)
        let used = Set(store.state.marks.entries(macId: home).map(\.color))
        XCTAssertFalse(used.contains(context.suggestedColor), "\(context.suggestedColor) is already in use")
        XCTAssertEqual(context.common.count, 4, "every mark of the Mac is a common one")
    }

    // MARK: edits

    func testAMarkSetThroughTheStoreShowsOnTheRowAndComesBack() async throws {
        await make()
        let key = MockData.endedAgentKey
        let item = try agent(home, key)
        let stored = try await store.setMark(MarkView(glyph: "q", color: "blue", label: " docs "), macId: home, agentKey: key)
        XCTAssertEqual(stored, MarkView(glyph: "Q", color: "blue", label: "docs"), "the Mac answers with what it kept")
        await eventually("the row to show it") { self.store.mark(of: item) == stored }
        let calls = await backend.sessionEditCalls
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls[0].agentKey, key)
    }

    func testAMarkTakenOffGoesFromTheRow() async throws {
        await make()
        let item = try agent(home, MockData.workingAgentKey)
        let stored = try await store.setMark(nil, macId: home, agentKey: MockData.workingAgentKey)
        XCTAssertNil(stored)
        await eventually("the row to lose it") { self.store.mark(of: item) == nil }
    }

    func testATitleSetThroughTheStoreRenamesTheRowAndReportsEveryLayer() async throws {
        await make()
        let key = MockData.idleAgentKey
        let report = try await store.setTitle("  Notes   cleanup ", macId: home, agentKey: key)
        XCTAssertEqual(report.title, "Notes cleanup", "the Mac keeps one space between words")
        XCTAssertEqual(report.layers.map(\.id), ["askhuman", "terminal", "native"])
        await eventually("the row to carry the title") { (try? self.agent(self.home, key))?.view.title == "Notes cleanup" }
    }

    func testAnEditTheMacRefusesLeavesTheRowAlone() async throws {
        await make()
        let item = try agent(home, MockData.workingAgentKey)
        let before = store.mark(of: item)
        await backend.setFailNextSessionEdit("unknown session")
        do {
            _ = try await store.setMark(MarkView(glyph: "X", color: "red"), macId: home, agentKey: MockData.workingAgentKey)
            XCTFail("the Mac said no")
        } catch {
            XCTAssertEqual(error as? BackendError, .rejected("unknown session"))
        }
        XCTAssertEqual(store.mark(of: item), before)
    }

    // MARK: why a Mac cannot be edited

    func testAnOnlineMacThatMarksCanBeEdited() async throws {
        await make()
        XCTAssertNil(store.sessionEditBlock(macId: home))
        XCTAssertTrue(store.canEditSessions(macId: home))
    }

    func testAnUnknownMacCannotBeEdited() async throws {
        await make()
        XCTAssertEqual(store.sessionEditBlock(macId: "nobody"), .unknownMac)
        XCTAssertFalse(store.canEditSessions(macId: "nobody"))
    }

    func testAnOlderMacIsToldApartFromAnOfflineOne() async throws {
        await make(.demo)
        XCTAssertEqual(store.sessionEditBlock(macId: home), .tooOld, "it is online and does not take edits")
        do {
            _ = try await store.setMark(MarkView(glyph: "X", color: "red"), macId: home, agentKey: MockData.workingAgentKey)
            XCTFail("an older Mac takes no edit")
        } catch {
            XCTAssertEqual(error as? BackendError, .rejected("unsupported"))
        }
    }

    func testAnOfflineMacCannotBeEditedUntilItIsBack() async throws {
        await make()
        await backend.setLink(.macOffline, for: home)
        await eventually("the Mac to read offline") { self.store.sessionEditBlock(macId: self.home) == .offline }
        XCTAssertFalse(store.canEditSessions(macId: home))
        do {
            _ = try await store.setTitle("Whatever", macId: home, agentKey: MockData.workingAgentKey)
            XCTFail("an offline Mac takes no edit")
        } catch {
            XCTAssertEqual(error as? BackendError, .macOffline)
        }

        await backend.setLink(.online, for: home)
        await eventually("the Mac to be editable again") { self.store.sessionEditBlock(macId: self.home) == nil }
    }

    // MARK: the target

    func testTheTargetIdentifiesTheSessionByMacAndKey() {
        let agent = AgentRef(kind: "claude", label: "Claude Code")
        let one = SessionMarkTarget(macId: "m1", macName: "Home", agentKey: "claude:s1", agent: agent, title: "Fix tests")
        let same = SessionMarkTarget(macId: "m1", macName: "Home", agentKey: "claude:s1", agent: agent, title: "Renamed")
        let other = SessionMarkTarget(macId: "m2", macName: "Office", agentKey: "claude:s1", agent: agent, title: nil)
        XCTAssertEqual(one.id, same.id, "a rename is the same session")
        XCTAssertNotEqual(one.id, other.id, "the same key on another Mac is another session")
    }
}
