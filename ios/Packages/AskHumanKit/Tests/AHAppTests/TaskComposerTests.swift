import XCTest
import AHProtocol
@testable import AHCore

@MainActor
final class TaskComposerTests: XCTestCase {
    private func options(
        mode: String = "ask", selectable: Bool = true, ready: Bool = true, enabled: Bool = true, workspaces: Int = 2
    ) -> TaskOptions {
        TaskOptions(
            enabled: enabled, permissionMode: mode,
            workspaces: (0..<workspaces).map { WorkspaceOption(id: "ws\($0)", label: "Project \($0)", subtitle: "~/p\($0)", pinned: $0 == 1) },
            agents: [
                AgentOption(kind: "cursor", label: "Cursor", ready: false, subtitle: "", permissionSelectable: false, reason: "Not installed"),
                AgentOption(kind: "claude", label: "Claude Code", ready: ready, subtitle: "", permissionSelectable: selectable),
            ]
        )
    }

    private func defaults() -> UserDefaults { UserDefaults(suiteName: "ah-test-" + UUID().uuidString)! }

    func testDefaultsPreferThePinnedWorkspaceAndTheFirstReadyAgent() {
        let composer = TaskComposer(macId: "mac")
        composer.applyDefaults(options: options(), defaults: defaults())
        XCTAssertEqual(composer.workspaceId, "ws1")
        XCTAssertEqual(composer.agentKind, "claude")
    }

    func testTheLastChoicesOfAMacAreRememberedWhenTheyAreStillOffered() {
        let store = defaults()
        let first = TaskComposer(macId: "mac")
        first.applyDefaults(options: options(), defaults: store)
        first.workspaceId = "ws0"
        first.remember(options: options(), defaults: store)

        let second = TaskComposer(macId: "mac")
        second.applyDefaults(options: options(), defaults: store)
        XCTAssertEqual(second.workspaceId, "ws0")

        let other = TaskComposer(macId: "other-mac")
        other.applyDefaults(options: options(), defaults: store)
        XCTAssertEqual(other.workspaceId, "ws1", "another Mac has its own memory")

        let gone = TaskComposer(macId: "mac")
        gone.applyDefaults(options: options(workspaces: 1), defaults: store)
        XCTAssertEqual(gone.workspaceId, "ws0")
    }

    func testAnInvalidSelectionIsReplacedButAValidOneStays() {
        let composer = TaskComposer(macId: "mac")
        composer.workspaceId = "vanished"
        composer.agentKind = "claude"
        composer.applyDefaults(options: options(), defaults: defaults())
        XCTAssertEqual(composer.workspaceId, "ws1")
        XCTAssertEqual(composer.agentKind, "claude")
    }

    func testThePermissionFollowsTheMacsSettingAndTheAgent() {
        let composer = TaskComposer(macId: "mac")
        composer.applyDefaults(options: options(), defaults: defaults())
        composer.permissionChoice = .yolo

        XCTAssertTrue(composer.offersPermissionChoice(in: options(mode: "ask")))
        XCTAssertEqual(composer.permission(in: options(mode: "ask")), "yolo")
        XCTAssertFalse(composer.offersPermissionChoice(in: options(mode: "agentDefault")))
        XCTAssertEqual(composer.permission(in: options(mode: "agentDefault")), "default", "the Mac's fixed setting wins")
        XCTAssertEqual(composer.permission(in: options(mode: "yolo")), "yolo")
        XCTAssertFalse(composer.offersPermissionChoice(in: options(mode: "ask", selectable: false)))
        XCTAssertEqual(composer.permission(in: options(mode: "ask", selectable: false)), "default", "an Agent without a mode cannot skip prompts")
    }

    func testWhenTheMacAsksTheChoiceIsNotPreselectedAndNeededToSubmit() {
        let composer = TaskComposer(macId: "mac")
        let asking = options(mode: "ask")
        composer.applyDefaults(options: asking, defaults: defaults())
        composer.text = "Fix the build"
        XCTAssertNil(composer.permissionChoice, "nothing is preselected")
        XCTAssertFalse(composer.canSubmit(options: asking), "the user has to choose")
        XCTAssertNil(composer.draft(options: asking))

        composer.permissionChoice = .standard
        XCTAssertTrue(composer.canSubmit(options: asking))
        XCTAssertEqual(composer.draft(options: asking)?.permission, "default")
        composer.permissionChoice = .yolo
        XCTAssertEqual(composer.draft(options: asking)?.permission, "yolo")

        XCTAssertNotNil(composer.draft(options: options(mode: "agentDefault")), "a fixed setting needs no choice")
        composer.permissionChoice = nil
        XCTAssertTrue(composer.canSubmit(options: options(mode: "ask", selectable: false)), "an Agent without a mode needs no choice")
    }

    func testAnotherAgentAsksForTheChoiceAgain() {
        let composer = TaskComposer(macId: "mac")
        composer.applyDefaults(options: options(), defaults: defaults())
        composer.permissionChoice = .yolo
        composer.selectAgent(composer.agentKind ?? "")
        XCTAssertEqual(composer.permissionChoice, .yolo, "the same Agent keeps it")
        composer.selectAgent("codex")
        XCTAssertNil(composer.permissionChoice)
    }

    func testSubmittingNeedsATextOrATodoAndAnAgentThatIsReady() {
        let composer = TaskComposer(macId: "mac")
        let choices = options()
        composer.applyDefaults(options: choices, defaults: defaults())
        composer.permissionChoice = .standard
        XCTAssertFalse(composer.canSubmit(options: choices), "nothing to do yet")
        composer.text = "  \n "
        XCTAssertFalse(composer.canSubmit(options: choices), "blank text does not count")
        composer.text = "Fix the build"
        XCTAssertTrue(composer.canSubmit(options: choices))
        XCTAssertFalse(composer.canSubmit(options: options(ready: false)), "the Agent is not ready")
        XCTAssertFalse(composer.canSubmit(options: options(enabled: false)), "the Mac does not allow tasks")

        composer.text = ""
        composer.todoId = "todo-1"
        XCTAssertTrue(composer.canSubmit(options: choices), "a TODO alone is enough")
    }

    func testTheTextIsLimitedLikeOnTheMac() {
        let composer = TaskComposer(macId: "mac")
        let choices = options()
        composer.applyDefaults(options: choices, defaults: defaults())
        composer.permissionChoice = .standard
        composer.text = String(repeating: "a", count: TaskComposer.maxChars)
        XCTAssertFalse(composer.overLimit)
        XCTAssertTrue(composer.canSubmit(options: choices))
        composer.text += "a"
        XCTAssertTrue(composer.overLimit)
        XCTAssertFalse(composer.canSubmit(options: choices))
        XCTAssertNil(composer.draft(options: choices))
    }

    func testTheDraftCarriesWhatTheUserChose() throws {
        let composer = TaskComposer(macId: "mac")
        let choices = options()
        composer.applyDefaults(options: choices, defaults: defaults())
        composer.permissionChoice = .standard
        composer.text = "  Fix the build \n"
        composer.todoId = "todo-9"
        let draft = try XCTUnwrap(composer.draft(options: choices))
        XCTAssertEqual(draft, TaskDraft(
            workspaceId: "ws1", workspaceName: "Project 1", agentKind: "claude", agentLabel: "Claude Code", permission: "default",
            todoId: "todo-9", text: "Fix the build"
        ))
    }

    func testSwitchingTheMacForgetsItsChoicesButNotTheText() {
        let composer = TaskComposer(macId: "mac")
        composer.applyDefaults(options: options(), defaults: defaults())
        composer.text = "Keep"
        composer.todoId = "t"
        composer.permissionChoice = .yolo
        composer.switchMac(to: "other")
        XCTAssertEqual(composer.macId, "other")
        XCTAssertNil(composer.workspaceId)
        XCTAssertNil(composer.agentKind)
        XCTAssertNil(composer.todoId)
        XCTAssertNil(composer.permissionChoice)
        XCTAssertEqual(composer.text, "Keep")
    }

    func testSkillsKeepTheirOrderAndRespectTheLimit() {
        let composer = TaskComposer(macId: "mac")
        XCTAssertFalse(composer.hasContent)
        let names = (0..<8).map { "skill-\($0)" }
        composer.addSkill(names[0])
        composer.addSkill(names[0])
        names.dropFirst().forEach { composer.addSkill($0) }
        composer.toggleSkill("over-limit")
        XCTAssertEqual(Wire.maxTaskSkills, 8)
        XCTAssertEqual(composer.selectedSkills, names)
        XCTAssertTrue(composer.hasContent)

        composer.toggleSkill(names[0])
        composer.toggleSkill(names[0])
        XCTAssertEqual(composer.selectedSkills, Array(names.dropFirst()) + [names[0]])
        composer.clearSkills()
        XCTAssertEqual(composer.selectedSkills, [])
        XCTAssertFalse(composer.hasContent)
    }

    func testSkillOnlyDraftAllowsCheckingChipsAndBlocksUnavailableChips() {
        let composer = TaskComposer(macId: "mac")
        let choices = options(mode: "agentDefault")
        composer.applyDefaults(options: choices, defaults: defaults())
        composer.text = "   \n"
        composer.addSkill("review")
        let matching = catalog(names: ["review"])
        XCTAssertTrue(composer.canSubmit(options: choices, skillsSupported: true, skillsState: .loading))
        XCTAssertTrue(composer.canSubmit(options: choices, skillsSupported: true, skillsState: .failed("failed")))
        XCTAssertTrue(composer.canSubmit(options: choices, skillsSupported: true, skillsState: matching))
        let draft = composer.draft(options: choices, skillsSupported: true, skillsState: matching)
        XCTAssertEqual(draft?.skills, ["review"])
        XCTAssertEqual(draft?.text, "")
        XCTAssertNil(draft?.todoId)

        let truncated = catalog(names: [], truncated: true)
        XCTAssertTrue(composer.hasUnavailableSkills(skillsSupported: true, catalogState: truncated))
        XCTAssertFalse(composer.canSubmit(options: choices, skillsSupported: true, skillsState: truncated))
        XCTAssertFalse(composer.canSubmit(options: choices, skillsSupported: false, skillsState: matching))
        composer.clearSkills()
        XCTAssertFalse(composer.canSubmit(options: choices, skillsSupported: true, skillsState: matching))
    }

    func testChipStateWhenTheDestinationChangesOrTheWorkspaceExpires() {
        let composer = TaskComposer(macId: "mac")
        composer.applyDefaults(options: options(), defaults: defaults())
        composer.addSkill("review")
        composer.text = "Keep this draft"
        XCTAssertEqual(composer.skillState(for: "review", skillsSupported: true, catalogState: catalog(names: ["review"])), .available)

        composer.selectAgent("cursor")
        XCTAssertEqual(composer.skillState(for: "review", skillsSupported: true, catalogState: nil), .checking)
        let expired = catalog(names: [], status: "workspaceExpired")
        XCTAssertEqual(composer.skillState(for: "review", skillsSupported: true, catalogState: expired), .checking)
        XCTAssertNil(composer.deliveryMode(in: expired))

        composer.applyDefaults(options: options(workspaces: 1), defaults: defaults())
        XCTAssertEqual(composer.workspaceId, "ws0")
        XCTAssertEqual(composer.text, "Keep this draft")
        XCTAssertEqual(composer.selectedSkills, ["review"])
        let another = catalog(names: ["deploy"])
        XCTAssertEqual(composer.skillState(for: "review", skillsSupported: true, catalogState: another), .unavailable)
        XCTAssertEqual(composer.deliveryMode(in: another), .firstNativeRestGuided)

        composer.switchMac(to: "older")
        XCTAssertEqual(composer.selectedSkills, ["review"])
        XCTAssertEqual(composer.skillState(for: "review", skillsSupported: false, catalogState: nil), .unavailable)
    }

    func testTaskLimitCountsTrimmedUnicodeScalars() {
        let composer = TaskComposer(macId: "mac")
        let choices = options(mode: "agentDefault")
        composer.applyDefaults(options: choices, defaults: defaults())
        composer.text = " \n" + String(repeating: "e\u{301}", count: 1500) + "\t "
        XCTAssertEqual(composer.charCount, 3000)
        XCTAssertTrue(composer.canSubmit(options: choices))
        composer.text += "🚀 "
        XCTAssertTrue(composer.overLimit)
        XCTAssertFalse(composer.canSubmit(options: choices))
    }

    func testPermissionChoiceIsRememberedPerAgentAndUnselectedWhenUnset() {
        let store = defaults()
        let agents = [
            AgentOption(kind: "claude", label: "Claude Code", ready: true, subtitle: "", permissionSelectable: true),
            AgentOption(kind: "codex", label: "Codex", ready: true, subtitle: "", permissionSelectable: true),
            AgentOption(kind: "pi", label: "Pi", ready: true, subtitle: "", permissionSelectable: false),
        ]
        let ws = [WorkspaceOption(id: "ws0", label: "Project", subtitle: "~/p", pinned: true)]
        let ask = TaskOptions(enabled: true, permissionMode: "ask", workspaces: ws, agents: agents)
        let fixed = TaskOptions(enabled: true, permissionMode: "agentDefault", workspaces: ws, agents: agents)
        let first = TaskComposer(macId: "mac")
        first.applyDefaults(options: ask, defaults: store)
        XCTAssertEqual(first.agentKind, "claude")
        XCTAssertNil(first.permissionChoice)

        // Submitting saves Claude's choice across Macs; Codex stays unselected.
        first.permissionChoice = .yolo
        first.remember(options: ask, defaults: store)
        first.selectAgent("codex")
        first.applyDefaults(options: ask, defaults: store)
        XCTAssertNil(first.permissionChoice)

        // Picking without remembering does not persist.
        first.permissionChoice = .standard
        let reopened = TaskComposer(macId: "mac-2")
        reopened.applyDefaults(options: ask, defaults: store)
        XCTAssertEqual(reopened.agentKind, "claude")
        XCTAssertEqual(reopened.permissionChoice, .yolo)
        reopened.selectAgent("codex")
        reopened.applyDefaults(options: ask, defaults: store)
        XCTAssertNil(reopened.permissionChoice)

        // Switching to Pi (non-selectable) clears active choice without clobbering Claude's memory.
        reopened.selectAgent("pi")
        reopened.applyDefaults(options: ask, defaults: store)
        XCTAssertNil(reopened.permissionChoice)
        reopened.remember(options: ask, defaults: store)

        // Fixed permission mode does not overwrite the saved ask-mode preference.
        reopened.selectAgent("claude")
        reopened.applyDefaults(options: fixed, defaults: store)
        reopened.remember(options: fixed, defaults: store)

        let finalComposer = TaskComposer(macId: "mac")
        finalComposer.applyDefaults(options: ask, defaults: store)
        XCTAssertEqual(finalComposer.agentKind, "claude")
        XCTAssertEqual(finalComposer.permissionChoice, .yolo)
    }

    private func catalog(names: [String], status: String = "ok", truncated: Bool? = nil) -> TaskSkillsState {
        .ready(TaskSkills(reqId: "catalog", workspaceId: "ws0", agentKind: "claude", status: status,
            deliveryMode: .firstNativeRestGuided, truncated: truncated, skills: names.map { SkillOption(name: $0, scope: .user) }))
    }
}
