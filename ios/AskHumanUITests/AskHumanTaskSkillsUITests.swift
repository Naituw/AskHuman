import XCTest

@MainActor
final class AskHumanTaskSkillsUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
    }

    private func openForm() {
        app = XCUIApplication()
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", "demo", "-AHLatency", "0",
            "-AHTab", "agents", "-AHNewTask", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
        ]
        app.launch()
        let codex = require("task-agent-codex")
        codex.tap()
        XCTAssertTrue(codex.isSelected)
        let permission = reveal("task-permission-default")
        permission.tap()
        XCTAssertTrue(permission.isSelected, permission.debugDescription)
    }

    func testAddSkillPickerSearchRefreshAndToggle() {
        openForm()
        openPicker()
        require("skill-picker-refresh").tap()
        _ = require("skill-option-ios-testflight")
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("UPLOAD")
        let option = require("skill-option-ios-testflight")
        XCTAssertFalse(element("skill-option-task-checklist").exists)
        option.tap()
        XCTAssertTrue(option.isSelected)
        option.tap()
        XCTAssertFalse(option.isSelected)
    }

    func testSlashSuggestionsRespectWordBoundariesAndReplaceTheQuery() {
        openForm()
        let editor = reveal("task-text")
        editor.tap()
        editor.typeText("src/views/Foo.swift https://example.com")
        XCTAssertFalse(element("task-skill-show-all").exists)

        editor.typeText(" 😀 /rev")
        reveal("task-skill-suggestion-review").tap()
        XCTAssertEqual(editor.value as? String, "src/views/Foo.swift https://example.com 😀 ")
        XCTAssertEqual(require("task-skill-chip-review").label, "Remove /review")
        editor.typeText("next /zzzz")
        _ = reveal("task-skill-no-match")
        XCTAssertEqual(editor.value as? String, "src/views/Foo.swift https://example.com 😀 next /zzzz")
        reveal("task-skill-show-all").tap()
        _ = require("skill-picker")
    }

    func testSkillOnlyTaskShowsItsSkillsInProgress() {
        openForm()
        let start = app.buttons["task-start"]
        assertStartBlocked()
        openPicker()
        require("skill-option-ios-testflight").tap()
        require("skill-option-review").tap()
        backFromPicker()
        let chip = reveal("task-skill-chip-ios-testflight")
        XCTAssertEqual(chip.label, "Remove /ios-testflight")
        XCTAssertTrue(start.isEnabled, start.debugDescription)
        start.tap()
        let summary = require("task-skills-summary")
        XCTAssertEqual(summary.label, "/ios-testflight, /review")
    }

    func testChangingWorkspaceMakesASelectedSkillUnavailableUntilRemoved() {
        openForm()
        let start = app.buttons["task-start"]
        openPicker()
        require("skill-option-ios-testflight").tap()
        require("skill-option-review").tap()
        backFromPicker()
        XCTAssertTrue(start.isEnabled)

        reveal("task-workspace", scrollingUp: false).tap()
        let workspace = app.staticTexts["askhuman-site"]
        XCTAssertTrue(workspace.waitForExistence(timeout: 10))
        workspace.tap()

        let chip = reveal("task-skill-chip-ios-testflight")
        XCTAssertEqual(chip.label, "Remove /ios-testflight, unavailable")
        assertStartBlocked()
        XCTAssertEqual(require("task-skills-unavailable").label, "Remove unavailable skills before starting the task.")
        chip.tap()
        XCTAssertTrue(start.isEnabled)
    }

    private func openPicker() {
        reveal("task-skills").tap()
        _ = require("skill-picker")
    }

    private func backFromPicker() {
        app.navigationBars["Skills"].buttons["New task"].tap()
    }

    private func assertStartBlocked(file: StaticString = #filePath, line: UInt = #line) {
        let start = app.buttons["task-start"]
        XCTAssertTrue(start.waitForExistence(timeout: 12), file: file, line: line)
        XCTAssertFalse(start.isEnabled, app.navigationBars["New task"].debugDescription, file: file, line: line)
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    @discardableResult
    private func require(_ id: String, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let target = element(id)
        XCTAssertTrue(target.waitForExistence(timeout: 12), id, file: file, line: line)
        return target
    }

    private func reveal(_ id: String, scrollingUp: Bool = true, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let target = element(id)
        let screen = app.frame.insetBy(dx: 0, dy: 55)
        for _ in 0..<8 {
            if target.exists {
                let frame = target.frame
                if screen.contains(CGPoint(x: frame.midX, y: frame.midY)), target.isHittable { return target }
            }
            if scrollingUp { app.swipeUp(velocity: .slow) } else { app.swipeDown(velocity: .slow) }
        }
        XCTFail("Could not scroll \(id) into view", file: file, line: line)
        return target
    }
}
