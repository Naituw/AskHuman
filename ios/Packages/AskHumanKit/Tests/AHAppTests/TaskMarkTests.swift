import XCTest
import AHProtocol
import AHStore
import AHMock
@testable import AHCore

/// The mark of a new task (docs/specs/session-marks.md D16): the form offers it for an Agent that would run in a terminal,
/// the task carries it, and the session wears it once its Agent has reported.
@MainActor
final class TaskMarkTests: XCTestCase {
    private func options(preset: Bool? = true) -> TaskOptions {
        TaskOptions(enabled: true, permissionMode: "agentDefault", workspaces: [
            WorkspaceOption(id: "w", label: "Project", subtitle: "", pinned: true, lastUsedAt: 0)
        ], agents: [
            AgentOption(kind: "claude", label: "Claude", ready: true, subtitle: "", permissionSelectable: false, markPreset: preset),
            AgentOption(kind: "codex", label: "Codex", ready: true, subtitle: "", permissionSelectable: false),
        ])
    }

    private func form(_ choices: TaskOptions) -> TaskComposer {
        let form = TaskComposer(macId: "mac")
        form.applyDefaults(options: choices, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        form.selectAgent("claude")
        form.text = "Do it"
        return form
    }

    private let release = MarkDraft(glyph: "r", color: "green", colorTouched: true, label: "发布")

    // MARK: the form

    func testOnlyAnAgentThatSaysSoOffersAMark() {
        let choices = options()
        let form = form(choices)
        XCTAssertTrue(form.offersMark(in: choices))
        form.selectAgent("codex")
        XCTAssertFalse(form.offersMark(in: choices), "the Codex App has no launch id to find the session by")
        XCTAssertFalse(form.offersMark(in: options(preset: nil)), "an older Mac says nothing")
    }

    func testTheMarkGoesOutWithTheTaskCleanedLikeEveryMark() throws {
        let choices = options()
        let form = form(choices)
        XCTAssertNil(try XCTUnwrap(form.draft(options: choices)).mark, "no mark chosen")
        form.markInput = release
        XCTAssertEqual(try XCTUnwrap(form.draft(options: choices)).mark, MarkView(glyph: "R", color: "green", label: "发布"))
        // A suggested colour alone is not a mark.
        form.markInput = MarkDraft(color: "teal")
        XCTAssertNil(try XCTUnwrap(form.draft(options: choices)).mark)
    }

    func testTheMarkStaysOffTheTaskOfAnAgentThatCannotCarryOne() throws {
        let choices = options()
        let form = form(choices)
        form.markInput = release
        form.selectAgent("codex")
        XCTAssertNil(try XCTUnwrap(form.draft(options: choices)).mark)
        // The choice is the form's, not the Agent's: it comes back with an Agent that can carry it.
        form.selectAgent("claude")
        XCTAssertEqual(try XCTUnwrap(form.draft(options: choices)).mark?.label, "发布")
    }

    func testAMarkTheMacWouldRefuseKeepsTheTaskFromStarting() {
        let choices = options()
        let form = form(choices)
        XCTAssertTrue(form.canSubmit(options: choices))
        form.markInput = MarkDraft(glyph: "ab", color: "green", colorTouched: true)
        XCTAssertFalse(form.markIsValid(in: choices))
        XCTAssertFalse(form.canSubmit(options: choices), "two characters are not a symbol")
        form.markInput = MarkDraft(glyph: "A", color: "green", colorTouched: true, label: "123456789")
        XCTAssertFalse(form.canSubmit(options: choices), "a label of nine characters is too long")
        form.markInput = release
        XCTAssertTrue(form.canSubmit(options: choices))
        // What cannot be sent does not matter for an Agent that takes no mark.
        form.markInput = MarkDraft(glyph: "ab", color: "green", colorTouched: true)
        form.selectAgent("codex")
        XCTAssertTrue(form.canSubmit(options: choices))
    }

    func testAnotherMacStartsWithoutTheMark() {
        let choices = options()
        let form = form(choices)
        form.markInput = release
        form.switchMac(to: "other")
        XCTAssertNil(form.markInput)
    }

    // MARK: over the mock Mac

    private func makeStore() async -> (MockBackend, AppStore) {
        let backend = MockBackend(scenario: .marks, latency: 0)
        let store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!)
        await store.start()
        await eventually("first state") { store.state.foreground && !store.state.agents.isEmpty }
        return (backend, store)
    }

    func testAMacThatDrawsMarksOffersThemToTerminalAgentsOnly() async throws {
        let (_, store) = await makeStore()
        await store.backend.loadTaskOptions(macId: MockData.homeMacId)
        await eventually("options") { if case .ready? = store.state.taskOptions[MockData.homeMacId] { return true } else { return false } }
        guard case .ready(let options)? = store.state.taskOptions[MockData.homeMacId] else { return XCTFail("no options") }
        let preset = { (kind: String) in options.agents.first { $0.kind == kind }?.markPreset }
        XCTAssertEqual(preset("claude"), true)
        XCTAssertEqual(preset("cursor"), true)
        XCTAssertNil(preset("codex"))
        XCTAssertNil(preset("grok"), "an Agent that cannot start offers nothing")
    }

    func testAMacThatPredatesMarksOffersNone() async throws {
        let backend = MockBackend(scenario: .demo, latency: 0)
        let store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: "ah-test-" + UUID().uuidString)!)
        await store.start()
        await eventually("first state") { store.state.foreground && !store.state.agents.isEmpty }
        await backend.loadTaskOptions(macId: MockData.homeMacId)
        await eventually("options") { if case .ready? = store.state.taskOptions[MockData.homeMacId] { return true } else { return false } }
        guard case .ready(let options)? = store.state.taskOptions[MockData.homeMacId] else { return XCTFail("no options") }
        XCTAssertTrue(options.agents.allSatisfy { $0.markPreset == nil })
    }

    func testTheSessionOfAMarkedTaskWearsTheMarkOnceItsAgentHasReported() async throws {
        let (backend, store) = await makeStore()
        let draft = TaskDraft(
            workspaceId: "ws-humaninloop", workspaceName: "HumanInLoop", agentKind: "claude", agentLabel: "Claude Code",
            permission: "default", mark: MarkView(glyph: "R", color: "green", label: "发布"), text: "Write release notes"
        )
        let id = try await store.backend.createTask(macId: MockData.homeMacId, draft: draft)
        let sent = await backend.createdTasks
        XCTAssertEqual(sent.last?.mark, MarkView(glyph: "R", color: "green", label: "发布"))
        await eventually("the Agent's session is followed") { store.state.tasks.first { $0.id == id }?.agentKey != nil }
        let key = try XCTUnwrap(store.state.tasks.first { $0.id == id }?.agentKey)
        await eventually("the mark is on the session") { store.mark(macId: MockData.homeMacId, agentKey: key) != nil }
        XCTAssertEqual(store.mark(macId: MockData.homeMacId, agentKey: key), MarkView(glyph: "R", color: "green", label: "发布"))
    }

    func testTheMarkContextOfTheFormSuggestsAColourNoSessionWears() async throws {
        let (_, store) = await makeStore()
        let form = TaskComposer(macId: MockData.homeMacId)
        let context = store.newTaskMarkContext(form)
        XCTAssertNil(context.current)
        XCTAssertFalse(context.common.isEmpty, "the marks in use on the Mac are offered")
        let used = Set(store.marksSlice.entries(macId: MockData.homeMacId).map(\.color))
        XCTAssertFalse(used.contains(context.suggestedColor))
    }
}
