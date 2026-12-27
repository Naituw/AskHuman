import XCTest

/// The marks on sessions and their editor (`docs/specs/session-marks.md` §6) through the real UI over the mock Macs, in
/// English or Chinese (`TEST_RUNNER_AH_UI_LANG=zh-Hans`). In the `marks` scenario both Macs mark sessions and five of them
/// carry one: the working Agent `claude:cc-flaky` has the green "T" with the label "tests", the waiting `cursor:cur-migrate`
/// a rocket, the idle `codex:cdx-notes` an "R" with a label of Chinese characters, the ended `cursor:cur-readme` a bug
/// labelled "docs".
@MainActor
final class AskHumanMarkUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    private let workingAgent = "claude:cc-flaky"
    private let idleAgent = "codex:cdx-notes"

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if let run = testRun, run.totalFailureCount > 0, app != nil { shot("failed-" + name.filter { $0.isLetter }) }
    }

    // MARK: helpers

    @discardableResult
    private func launch(scenario: String = "marks", open: String? = nil, extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        var arguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHWebMarkdown", "NO",
            "-AHTab", "agents",
            "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ]
        if let open { arguments += ["-AHOpenAgent", open] }
        app.launchArguments = arguments + extra
        app.launch()
        self.app = app
        return app
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    @discardableResult
    private func requireElement(_ id: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let found = element(id)
        XCTAssertTrue(found.waitForExistence(timeout: timeout), "\(id) did not appear", file: file, line: line)
        return found
    }

    /// The waits are long on purpose: a machine busy with other builds answers a tap seconds late.
    private func gone(_ id: String, timeout: TimeInterval = 30) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element(id))
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    /// A button by identifier: a SwiftUI button and the text inside it both carry the identifier, and only the button knows
    /// whether it is enabled.
    private func button(_ id: String) -> XCUIElement {
        app.buttons[id]
    }

    private func text(_ label: String) -> XCUIElement {
        app.staticTexts[label].firstMatch
    }

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "\(language)-\(name)"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Replaces what a text field holds with `value`: the caret goes to the end of the text and the characters are deleted.
    private func replaceText(in field: XCUIElement, with value: String) {
        // A tap during the sheet's presentation can be dropped; the keyboard says whether the field took it. The element's
        // frame is the whole form row, so the tap stays clear of the row's trailing padding, which is not the text field.
        for _ in 0..<2 {
            field.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5)).tap()
            if app.keyboards.firstMatch.waitForExistence(timeout: 4) { break }
        }
        if let current = field.value as? String, !current.isEmpty, current != field.placeholderValue {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        field.typeText(value)
    }

    /// Scrolls the form until the element exists (a lazy form only creates the rows near the visible area).
    @discardableResult
    private func reveal(_ id: String) -> XCUIElement {
        var tries = 0
        while !element(id).exists, tries < 8 {
            app.swipeDown(velocity: .slow)
            tries += 1
        }
        tries = 0
        while !element(id).exists, tries < 8 {
            app.swipeUp(velocity: .slow)
            tries += 1
        }
        return requireElement(id)
    }

    private func openEditorFromTheAgentPage() {
        requireElement("agent-mark-avatar").tap()
        let edit = app.buttons[localized("Edit Mark and Title…", "编辑标记与标题…")].firstMatch
        XCTAssertTrue(edit.waitForExistence(timeout: 10), "tapping the Agent avatar opens the mark menu")
        edit.tap()
        requireElement("mark-editor")
    }

    // MARK: display

    func testTheListShowsTheLabelsOfTheMarks() throws {
        launch()
        requireElement("agent-row-\(workingAgent)")
        XCTAssertTrue(text("tests").waitForExistence(timeout: 20), "the label of the working Agent's mark is beside its title")
        XCTAssertTrue(text("发布").exists || app.staticTexts.matching(identifier: "发布").count > 0, "a label of Chinese characters")
        shot("agents-with-marks")
    }

    func testTheInboxRowsShowTheMarksOfTheirSessions() throws {
        launch(extra: ["-AHTab", "inbox"])
        requireElement("inbox-row-req-migration")
        // The request of the waiting Cursor session carries the rocket; the permission request, the "tests" mark.
        XCTAssertTrue(text("tests").waitForExistence(timeout: 20), "the label of the session that asks")
        shot("inbox-with-marks")
    }

    func testTheRequestPageShowsTheMarkOfItsSession() throws {
        launch(extra: ["-AHOpen", "req-permission"])
        requireElement("request-title")
        XCTAssertTrue(text("tests").waitForExistence(timeout: 20), "the label is beside the title")
        shot("request-with-mark")
    }

    func testHistoryShowsTheMarksOfTheSessionsThatAsked() throws {
        launch(extra: ["-AHTab", "history"])
        requireElement("history-row-req-old-1")
        XCTAssertTrue(text("tests").waitForExistence(timeout: 20), "the history row of the session has its label")
        shot("history-with-marks")
        requireElement("history-row-req-old-1").tap()
        requireElement("history-title")
        XCTAssertTrue(text("tests").waitForExistence(timeout: 20), "the detail's header too")
        shot("history-detail-with-mark")
    }

    func testTheAgentPageShowsTheMarkOnItsTappableAvatarWithoutATopLevelButton() throws {
        launch(open: workingAgent)
        requireElement("agent-mark-avatar")
        XCTAssertTrue(app.navigationBars.firstMatch.waitForExistence(timeout: 20))
        XCTAssertFalse(element("agent-mark-button").exists, "the top-level tag toolbar button is removed")
        shot("agent-page-with-mark")
        requireElement("agent-mark-avatar").tap()
        let edit = app.buttons[localized("Edit Mark and Title…", "编辑标记与标题…")].firstMatch
        let clear = app.buttons[localized("Clear Mark", "清除标记")].firstMatch
        XCTAssertTrue(edit.waitForExistence(timeout: 10), "the avatar menu offers editing")
        XCTAssertTrue(clear.exists, "a marked session offers clearing from the avatar menu")
        shot("agent-avatar-menu")
    }

    func testSessionInfoSheetOffersMarkEditingFromAvatarAndActionRow() throws {
        launch(extra: ["-AHOpen", "req-permission"])
        requireElement("request-title").tap()
        requireElement("session-info-sheet")
        requireElement("session-info-mark-avatar")
        shot("session-info-with-mark")

        // Opening the editor from the 40pt avatar menu inside SessionInfoSheet dismisses the sheet cleanly first.
        requireElement("session-info-mark-avatar").tap()
        let clear = app.buttons[localized("Clear Mark", "清除标记")].firstMatch
        XCTAssertTrue(clear.waitForExistence(timeout: 10), "the avatar menu (not the bottom row) opened")
        let edit = app.buttons[localized("Edit Mark and Title…", "编辑标记与标题…")].firstMatch
        XCTAssertTrue(edit.exists, "the SessionInfoSheet avatar menu offers editing")
        shot("session-info-avatar-menu")
        edit.tap()
        requireElement("mark-editor")
        XCTAssertTrue(gone("session-info-sheet"), "SessionInfoSheet dismissed before presenting the editor")
        // Starts from the live Agent's current title rather than the request's older snapshot title.
        XCTAssertEqual(requireElement("mark-editor-title").value as? String, "Fix flaky popup tests")
        app.buttons[localized("Cancel", "取消")].firstMatch.tap()
        XCTAssertTrue(gone("mark-editor"))

        // Reopen SessionInfoSheet and open the editor via the bottom action row beside View Live Agent.
        requireElement("request-title").tap()
        requireElement("session-info-sheet")
        let row = requireElement("session-info-edit-mark")
        row.tap()
        requireElement("mark-editor")
        XCTAssertTrue(gone("session-info-sheet"))
    }

    func testSessionInfoSheetClearMarkFailureShowsInSheetAlert() throws {
        launch(extra: ["-AHOpen", "req-permission", "-AHFailSessionEdit", "session locked"])
        requireElement("request-title").tap()
        requireElement("session-info-sheet")
        requireElement("session-info-mark-avatar").tap()
        let clear = app.buttons[localized("Clear Mark", "清除标记")].firstMatch
        XCTAssertTrue(clear.waitForExistence(timeout: 10))
        clear.tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 15), "clear failure shows an alert on top of SessionInfoSheet")
        XCTAssertTrue(
            alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "session locked")).count > 0,
            "the Mac's refusal is shown: \(alert.debugDescription)"
        )
        alert.buttons.firstMatch.tap()
        XCTAssertTrue(element("session-info-sheet").exists, "SessionInfoSheet stays open after dismissing the alert")
    }

    func testTheAgentAvatarMenuShowsDisabledReasonOnOlderMac() throws {
        launch(scenario: "demo", open: workingAgent)
        requireElement("agent-mark-avatar").tap()
        let reason = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", localized("Update AskHuman on the computer", "更新这台电脑上的 AskHuman"))).firstMatch
        XCTAssertTrue(reason.waitForExistence(timeout: 10), "older Mac explains why in the avatar menu")
        XCTAssertFalse(reason.isEnabled)
    }

    func testSessionInfoSheetAvatarExplainsWhenRequestHasNoSession() throws {
        launch(scenario: "demo", extra: ["-AHOpen", "req-permission"])
        requireElement("request-title").tap()
        requireElement("session-info-sheet")
        XCTAssertFalse(element("session-info-edit-mark").exists, "a request without an Agent session omits the bottom edit row")
        requireElement("session-info-mark-avatar").tap()
        let reason = app.buttons[localized("This request has no Agent session to mark", "这条请求没有可标记的 Agent 会话")].firstMatch
        XCTAssertTrue(reason.waitForExistence(timeout: 10), "the avatar menu explains why a sessionless request cannot be marked")
        XCTAssertFalse(reason.isEnabled)
    }

    func testAMacThatDoesNotMarkShowsNoLabels() throws {
        launch(scenario: "demo")
        requireElement("agent-row-\(workingAgent)")
        XCTAssertFalse(text("tests").exists)
    }

    // MARK: the editor

    func testTheEditorChangesTheMarkAndTheTitleTogether() throws {
        launch(open: idleAgent)
        openEditorFromTheAgentPage()
        shot("editor-opened")

        // The editor starts from the mark the session has.
        XCTAssertEqual(element("mark-editor-glyph").value as? String, "R")
        XCTAssertEqual(element("mark-editor-label").value as? String, "发布")

        // A new title, another icon, another colour, another label.
        replaceText(in: requireElement("mark-editor-title"), with: "Docs polish")
        app.keyboards.buttons[localized("Done", "完成")].firstMatch.tap()
        reveal("mark-icon-rocket").tap()
        reveal("mark-color-violet").tap()
        reveal("mark-editor-label")
        replaceText(in: element("mark-editor-label"), with: "Beta")
        shot("editor-filled")

        button("mark-editor-save").tap()
        // The title was saved, so the sheet stays open to say how each layer took it.
        requireElement("mark-editor-report")
        shot("editor-report")
        button("mark-editor-done").tap()
        XCTAssertTrue(gone("mark-editor"), "the sheet closed")

        XCTAssertTrue(app.navigationBars["Docs polish"].waitForExistence(timeout: 20), "the page carries the new title")
        let pill = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Beta")).firstMatch
        XCTAssertTrue(pill.waitForExistence(timeout: 20), "the new label is on the page's row")
        shot("editor-done")
    }

    func testAMarkAloneClosesTheSheetWithoutAReport() throws {
        launch(open: idleAgent)
        openEditorFromTheAgentPage()
        reveal("mark-color-pink").tap()
        button("mark-editor-save").tap()
        XCTAssertTrue(gone("mark-editor"), "a mark has no layers to report")
    }

    func testSaveIsOffUntilSomethingChanged() throws {
        launch(open: idleAgent)
        openEditorFromTheAgentPage()
        XCTAssertTrue(button("mark-editor-save").waitForExistence(timeout: 20))
        XCTAssertFalse(button("mark-editor-save").isEnabled, "nothing changed")
        reveal("mark-color-gold").tap()
        XCTAssertTrue(button("mark-editor-save").isEnabled)
    }

    func testAnInvalidSymbolIsSaidAndCannotBeSaved() throws {
        launch(open: idleAgent)
        openEditorFromTheAgentPage()
        reveal("mark-editor-glyph")
        replaceText(in: element("mark-editor-glyph"), with: "AB")
        requireElement("mark-editor-glyph-invalid")
        XCTAssertFalse(button("mark-editor-save").isEnabled)
        shot("editor-invalid-glyph")
    }

    func testTheMacRefusingAnEditIsShownAndKeepsTheSheetOpen() throws {
        launch(open: idleAgent, extra: ["-AHFailSessionEdit", "unknown session"])
        openEditorFromTheAgentPage()
        reveal("mark-color-gold").tap()
        button("mark-editor-save").tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 20), "the refusal is said")
        XCTAssertTrue(
            alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "unknown session")).count > 0,
            "the Mac's words are shown: \(alert.debugDescription)"
        )
        shot("editor-refused")
        alert.buttons.firstMatch.tap()
        XCTAssertTrue(element("mark-editor").exists, "the sheet is still open to try again")
    }

    func testTheMarkCanBeTakenOff() throws {
        launch(open: idleAgent)
        openEditorFromTheAgentPage()
        reveal("mark-editor-clear")
        shot("editor-bottom")
        element("mark-editor-clear").tap()
        button("mark-editor-save").tap()
        XCTAssertTrue(gone("mark-editor"))
    }

    // MARK: the mark of a new task

    func testTheNewTaskFormOffersAMarkForAnAgentThatRunsInATerminal() throws {
        launch(extra: ["-AHNewTask", "YES"])
        requireElement("task-agent-claude")
        XCTAssertTrue(element("task-mark").waitForExistence(timeout: 20), "Claude would start in a terminal")
        XCTAssertTrue(element("task-mark").label.contains(localized("None", "无")), element("task-mark").label)
        shot("task-form-mark-row")
        requireElement("task-agent-codex").tap()
        XCTAssertTrue(gone("task-mark"), "the Codex App has no launch id to find the session by")
        requireElement("task-agent-claude").tap()
        XCTAssertTrue(element("task-mark").waitForExistence(timeout: 20), "the row is back with an Agent that can carry a mark")
    }

    func testAnOldMacOffersNoMarkInTheNewTaskForm() throws {
        launch(scenario: "demo", extra: ["-AHNewTask", "YES"])
        requireElement("task-agent-claude")
        XCTAssertFalse(element("task-mark").waitForExistence(timeout: 3), "a Mac that predates marks does not say it can carry one")
    }

    func testAMarkMadeInTheFormGoesOnTheSessionOfTheTask() throws {
        launch(extra: ["-AHNewTask", "YES"])
        requireElement("task-agent-claude")
        requireElement("task-mark").tap()
        requireElement("task-mark-page")
        shot("task-mark-page")
        reveal("mark-icon-rocket").tap()
        reveal("mark-color-violet").tap()
        reveal("mark-editor-label")
        replaceText(in: element("mark-editor-label"), with: "Beta")
        shot("task-mark-page-filled")
        app.navigationBars[localized("Mark", "标记")].buttons.firstMatch.tap()

        // The form shows the mark that was made.
        XCTAssertTrue(element("task-mark").waitForExistence(timeout: 20))
        XCTAssertTrue(element("task-mark").label.contains("Beta"), element("task-mark").label)
        shot("task-form-with-mark")

        reveal("task-permission-default")
        requireElement("task-permission-default").tap()
        let field = reveal("task-text")
        field.tap()
        field.typeText("Write the release notes")
        requireElement("task-start").tap()
        _ = requireElement("task-progress")
        requireElement("task-close").tap()

        // The session the task became wears the mark as soon as the Mac knows it.
        XCTAssertTrue(text("Beta").waitForExistence(timeout: 30), "the new session's row carries the label of the mark")
        shot("task-session-with-mark")
    }

    func testAMarkTheMacWouldRefuseKeepsTheTaskFromStarting() throws {
        launch(extra: ["-AHNewTask", "YES"])
        requireElement("task-agent-claude")
        requireElement("task-mark").tap()
        requireElement("task-mark-page")
        let glyph = reveal("mark-editor-glyph")
        glyph.tap()
        glyph.typeText("ab")
        XCTAssertTrue(element("mark-editor-glyph-invalid").waitForExistence(timeout: 10), "the page says why")
        app.navigationBars[localized("Mark", "标记")].buttons.firstMatch.tap()
        XCTAssertTrue(element("task-mark").waitForExistence(timeout: 20))
        XCTAssertTrue(element("task-mark").label.contains(localized("Check the mark", "检查标记")), element("task-mark").label)
        shot("task-form-bad-mark")
        reveal("task-permission-default")
        requireElement("task-permission-default").tap()
        let field = reveal("task-text")
        field.tap()
        field.typeText("Write the release notes")
        requireElement("task-start")
        XCTAssertFalse(button("task-start").isEnabled, "two characters are not a symbol")
    }

    // MARK: the menu of a row

    func testALongPressOnARowOffersTheEditor() throws {
        launch()
        let row = requireElement("agent-row-\(workingAgent)")
        row.press(forDuration: 1.2)
        let edit = app.buttons[localized("Edit Mark and Title…", "编辑标记与标题…")]
        XCTAssertTrue(edit.waitForExistence(timeout: 10), "the menu has the entry")
        shot("row-menu")
        edit.tap()
        requireElement("mark-editor")
    }

    func testAnOlderMacSaysWhyItsRowsCannotBeEdited() throws {
        launch(scenario: "demo")
        let row = requireElement("agent-row-\(workingAgent)")
        row.press(forDuration: 1.2)
        let reason = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", localized("Update AskHuman on the computer", "更新这台电脑上的 AskHuman"))).firstMatch
        XCTAssertTrue(reason.waitForExistence(timeout: 10), "the disabled entry says why")
        XCTAssertFalse(reason.isEnabled)
        shot("row-menu-old-mac")
    }
}
