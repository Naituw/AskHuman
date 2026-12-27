import XCTest

/// The Todos tab (`docs/specs/ios-todos.md`) through the real UI over the mock backend, in English or Chinese
/// (`TEST_RUNNER_AH_UI_LANG=zh-Hans`). The demo's Home MacBook Pro syncs its todos through iCloud and the Office
/// iMac keeps its own; "AskHuman" is the project with the most to look at.
@MainActor
final class AskHumanTodosUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    private let askHuman = "a1b2c3d4e5f60001"
    private let officeWork = "b1b2c3d4e5f60001"

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        // What the screen looked like when a test failed.
        if let run = testRun, run.totalFailureCount > 0, app != nil { shot("failed-" + name.filter { $0.isLetter }) }
    }

    // MARK: helpers

    @discardableResult
    private func launch(scenario: String = "demo", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHTab", "todos",
            "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ] + extra
        app.launch()
        self.app = app
        return app
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func requireElement(_ id: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let found = element(id)
        XCTAssertTrue(found.waitForExistence(timeout: timeout), "\(id) did not appear", file: file, line: line)
        return found
    }

    private func gone(_ id: String, timeout: TimeInterval = 10) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element(id))
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    /// Anything on screen whose label contains `label` (a row is one button that folds its texts into its label).
    private func text(_ label: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", label)).firstMatch
    }

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    /// Whether the system puts the line under a menu item's title (its subtitle) into the accessibility tree. iOS 27.0 folds it
    /// into the item's label; iOS 26.2 leaves the label at the title, although the line is drawn (it is on the screenshots).
    private var exposesMenuSubtitles: Bool {
        if #available(iOS 27.0, *) { return true }
        return false
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Swipes a row to the right from well inside it: starting at the screen's edge would be the back gesture.
    private func swipeRight(_ id: String) {
        let row = requireElement(id)
        let from = row.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.5))
        let to = row.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5))
        from.press(forDuration: 0.05, thenDragTo: to)
    }

    /// The mirror of `swipeRight`: opens the row's trailing actions.
    private func swipeLeft(_ id: String) {
        let row = requireElement(id)
        let from = row.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5))
        let to = row.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.5))
        from.press(forDuration: 0.05, thenDragTo: to)
    }

    /// The list hands the keyboard back when it is dragged down.
    private func dismissKeyboard() {
        guard app.keyboards.count > 0 else { return }
        let list = element("todo-project-screen")
        list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2))
            .press(forDuration: 0.05, thenDragTo: list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1.0)))
    }

    /// A text field with nothing in it reports its placeholder as its value.
    private func isEmpty(_ field: XCUIElement) -> Bool {
        let value = field.value as? String ?? ""
        return value.isEmpty || value == field.placeholderValue
    }

    /// Opens the project list's menu and picks a source.
    private func choose(source id: String) {
        requireElement("todo-source-menu").tap()
        requireElement("todo-source-" + id).tap()
    }

    // MARK: tests

    func testTheTabListsTheProjectsOfTheFirstMacWithItsSyncLine() {
        launch()
        _ = requireElement("todo-project-" + askHuman)
        _ = requireElement("todo-sync-line")
        XCTAssertTrue(app.tabBars.buttons[localized("Todos", "待办")].exists)
        shot("todos-projects")
    }

    func testTheSourceMenuSwitchesBetweenICloudAndAMac() {
        launch()
        _ = requireElement("todo-project-" + askHuman)

        requireElement("todo-source-menu").tap()
        _ = requireElement("todo-source-icloud")
        shot("todos-source-menu")
        element("todo-source-icloud").tap()
        _ = requireElement("todo-sync-line")
        XCTAssertTrue(text(localized("via Home MacBook Pro", "经由 Home MacBook Pro")).waitForExistence(timeout: 10), "iCloud names the Mac that serves it")
        shot("todos-icloud")

        choose(source: "mac:mockofficemacmacmacmacmac")
        _ = requireElement("todo-project-" + officeWork)
        XCTAssertFalse(element("todo-sync-line").exists, "the Office iMac does not sync")
        shot("todos-office")
    }

    /// Both Macs sync through iCloud: they are one entry of the menu (named after them), the projects only the Office iMac
    /// has are listed under it, and the Agents of both Macs put their dots on the projects of the repositories they work in.
    func testMacsThatBothSyncAreOneICloudSourceWithTheirOwnProjectsAndTheAgentsDots() {
        launch(scenario: "bothSync")
        let billing = "a1b2c3d4e5f60002"
        let intranet = "b1b2c3d4e5f60004"
        _ = requireElement("todo-project-" + askHuman)
        _ = requireElement("todo-project-" + intranet)
        shot("todos-both-sync")

        // The Office iMac's Agent works on the repository of Billing Service, which the Home MacBook Pro lists.
        XCTAssertTrue(
            element("todo-project-" + billing).label.contains(localized("An Agent is working here", "有 Agent 正在这里工作")),
            "the dot of the Agent that works on the other Mac: \(element("todo-project-" + billing).label)"
        )
        XCTAssertTrue(
            element("todo-project-" + askHuman).label.contains(localized("An Agent is waiting for you here", "有 Agent 正在这里等你回复")),
            "an Agent that waits for you wins over the one that works: \(element("todo-project-" + askHuman).label)"
        )

        // What only the Office iMac has is listed under a header of its own, and opens on that Mac.
        XCTAssertTrue(text(localized("Only on Office iMac", "仅在 Office iMac")).exists)
        requireElement("todo-source-menu").tap()
        let icloud = requireElement("todo-source-icloud")
        if exposesMenuSubtitles {
            XCTAssertTrue(icloud.label.contains("Home MacBook Pro") && icloud.label.contains("Office iMac"), "iCloud names its Macs: \(icloud.label)")
        }
        XCTAssertFalse(element("todo-source-mac:mockhomemacmacmacmacmacmac").exists, "a Mac that syncs has no entry of its own")
        XCTAssertFalse(element("todo-source-mac:mockofficemacmacmacmacmac").exists)
        shot("todos-both-sync-menu")
        icloud.tap()

        element("todo-project-" + intranet).tap()
        _ = requireElement("todo-row-todo-in-1")
        XCTAssertTrue(
            text(localized("Only on Office iMac, not synced", "仅在 Office iMac，未同步")).waitForExistence(timeout: 10),
            "the page says which Mac the project is on"
        )
        _ = requireElement("todo-add-field")
        shot("todos-both-sync-project")
    }

    func testAddingFinishingEditingAndRestoringATodo() {
        launch()
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-row-todo-ah-1")

        // Add one.
        let field = requireElement("todo-add-field")
        field.tap()
        field.typeText("Ship the todo tab")
        requireElement("todo-add-send").tap()
        XCTAssertTrue(text("Ship the todo tab").waitForExistence(timeout: 10))
        dismissKeyboard()
        shot("todos-added")

        // Finish the first one: it leaves the queue and shows up in the history.
        swipeRight("todo-row-todo-ah-1")
        app.buttons[localized("Done", "完成")].firstMatch.tap()
        XCTAssertTrue(gone("todo-row-todo-ah-1"), "a finished todo leaves the queue")
        requireElement("todo-history-toggle").tap()
        _ = requireElement("todo-done-todo-ah-1")
        shot("todos-history")

        // Bring it back.
        swipeRight("todo-done-todo-ah-1")
        app.buttons[localized("Restore", "恢复")].firstMatch.tap()
        _ = requireElement("todo-row-todo-ah-1")

        // Edit another one.
        element("todo-row-todo-ah-2").tap()
        let edit = requireElement("todo-edit-field")
        edit.tap()
        edit.typeText(" (edited)")
        shot("todos-edit")
        requireElement("todo-edit-save").tap()
        XCTAssertTrue(text("(edited)").waitForExistence(timeout: 10))
    }

    func testTheAddFieldIsEmptyAgainAfterSending() {
        launch()
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-row-todo-ah-1")

        let field = requireElement("todo-add-field")
        field.tap()
        field.typeText("Call the plumber")
        requireElement("todo-add-send").tap()
        XCTAssertTrue(text("Call the plumber").waitForExistence(timeout: 10), "the todo was added")
        shot("todos-add-field-after-send")
        XCTAssertTrue(isEmpty(field), "the field is empty again, not \(String(describing: field.value))")
    }

    /// A tap on Send that lands in the same update as the last keystroke used to leave the typed text in the field
    /// now and then, while the page already said it was empty. The app types and sends in the same turn, again and
    /// again (`-AHTodoAddStress`), and counts the fields that kept their text, which is a good share of them when
    /// the field is cleared through its binding only.
    func testSendingRightAfterTypingAlwaysEmptiesTheField() {
        launch(extra: ["-AHTodoAddStress", "YES"])
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-row-todo-ah-1")
        requireElement("todo-add-field").tap()
        let report = requireElement("todo-add-stress-result", timeout: 90)
        XCTAssertTrue(report.label.hasPrefix("kept 0 of "), "the field kept its text: \(report.label)")
        shot("todos-add-stress")
    }

    func testDraggingATodoUpChangesTheOrder() {
        launch()
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-row-todo-ah-1")
        _ = requireElement("todo-row-todo-ah-4")
        XCTAssertLessThan(element("todo-row-todo-ah-1").frame.minY, element("todo-row-todo-ah-4").frame.minY)

        // Edit mode shows a handle on every row; the last todo is dragged above the first.
        requireElement("todo-reorder").tap()
        // The handle's label is "Reorder <row>" in English and "对<row>重新排序" in Chinese.
        let handles = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", localized("Reorder", "重新排序")))
        XCTAssertTrue(handles.firstMatch.waitForExistence(timeout: 10), "edit mode offers handles; \(app.debugDescription)")
        let last = handles.element(boundBy: handles.count - 1)
        let start = last.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        let first = element("todo-row-todo-ah-1").coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.05))
        // A table only starts to move a row once it has been held and then dragged slowly.
        start.press(forDuration: 1.0, thenDragTo: first, withVelocity: .slow, thenHoldForDuration: 1.0)
        shot("todos-reordered")

        requireElement("todo-reorder").tap()
        let moved = element("todo-row-todo-ah-4").frame.minY < element("todo-row-todo-ah-1").frame.minY
        XCTAssertTrue(moved, "the dragged todo is now above the first one")
    }

    /// Swiping the row open and tapping Delete is the whole gesture: no dialog asks again.
    func testDeletingATodoTakesTheSwipeAndTheTapOnly() {
        launch()
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-row-todo-ah-3")
        swipeLeft("todo-row-todo-ah-3")
        let delete = app.buttons[localized("Delete", "删除")].firstMatch
        XCTAssertTrue(delete.waitForExistence(timeout: 10), "swiping the row left reveals Delete")
        shot("todos-delete-swiped")
        delete.tap()
        XCTAssertTrue(gone("todo-row-todo-ah-3"), "the todo is gone after that one tap")
        XCTAssertFalse(text(localized("Delete this todo?", "删除这条待办？")).exists, "nothing asks for a second confirmation")
        _ = requireElement("todo-row-todo-ah-4")
        shot("todos-deleted")
    }

    func testAMacThatPredatesTodosAsksForAnUpdate() {
        launch(scenario: "outdated")
        XCTAssertTrue(
            text(localized("This computer needs an update", "这台电脑需要更新")).waitForExistence(timeout: 20),
            "the page says why there is nothing to show"
        )
        XCTAssertTrue(
            text(localized("Update AskHuman on Home MacBook Pro", "请先更新 Home MacBook Pro 上的 AskHuman")).exists,
            "and names the Mac to update"
        )
        XCTAssertFalse(element("todo-project-" + askHuman).exists, "nothing is asked of a Mac that does not know todos")
        shot("todos-needs-update")

        // The menu lists the Macs, none of which can be chosen.
        requireElement("todo-source-menu").tap()
        let office = requireElement("todo-source-mac:mockofficemacmacmacmacmac")
        XCTAssertFalse(office.isEnabled, "an outdated Mac cannot be chosen")
        if exposesMenuSubtitles {
            XCTAssertTrue(text(localized("Needs an update", "需要更新")).exists, "the menu says what is wrong with it")
        }
        shot("todos-needs-update-menu")
    }

    func testAMacThatCannotBeReachedSaysSo() {
        launch(scenario: "offline")
        _ = requireElement("todo-projects")
        XCTAssertTrue(
            text(localized("Computer not reachable", "电脑暂时连不上")).waitForExistence(timeout: 20)
                || element("notice-todo-stale").waitForExistence(timeout: 5),
            "an unreachable Mac is named"
        )
        shot("todos-offline")
    }
}
