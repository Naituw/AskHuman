import XCTest

/// Todos as a place Agents and the person work together (`docs/specs/todo-collaboration.md`) through the real UI over the mock
/// backend, in English or Chinese (`TEST_RUNNER_AH_UI_LANG=zh-Hans`): who is on a todo, the thread of notes and questions, and
/// the links a message holds to a todo. The `todoCollab` scenario's AskHuman project has one todo an Agent works on and asked
/// about, one only an Agent works on, a reminder, one with a note of the person's, and finished ones; one request links to some.
@MainActor
final class AskHumanTodoCollabUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    private let askHuman = "a1b2c3d4e5f60001"
    private let working = "todo-ah-1"
    private let claimed = "todo-ah-2"
    private let reminder = "todo-ah-3"
    private let doneByAgent = "todo-ah-d1"

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if let run = testRun, run.totalFailureCount > 0, app != nil { shot("failed-" + name.filter { $0.isLetter }) }
    }

    // MARK: helpers

    @discardableResult
    private func launch(tab: String, extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", "todoCollab", "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHTab", tab,
            "-AHDeveloperMode", "NO", "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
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
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func openProject() {
        requireElement("todo-project-" + askHuman).tap()
        _ = requireElement("todo-project-screen")
    }

    /// Scrolls until the element can be tapped. A list builds only the rows near the screen, and the bar at the bottom of
    /// a project's list covers its end (on a small screen, the rows of the history) until the list is scrolled.
    @discardableResult
    private func reveal(_ id: String, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let target = element(id)
        let bar = element("todo-add-field")
        _ = target.waitForExistence(timeout: 5)
        func reachable() -> Bool {
            guard target.exists, target.isHittable else { return false }
            return !bar.exists || target.frame.maxY < bar.frame.minY - 12
        }
        var swipes = 0
        while !reachable(), swipes < 6 {
            app.swipeUp()
            swipes += 1
        }
        XCTAssertTrue(reachable(), "\(id) could not be brought within reach", file: file, line: line)
        return target
    }

    // MARK: the list

    /// A row says who is on its todo, or that it waits for the person (D3, D17).
    func testRowsSayWhoIsOnATodoAndWhatWaitsForTheReply() {
        launch(tab: "todos")
        openProject()
        let waiting = requireElement("todo-row-" + working).label
        XCTAssertTrue(waiting.contains(localized("Waiting for your reply", "等你回复")), "the todo with a question: \(waiting)")
        let onIt = requireElement("todo-row-" + claimed).label
        XCTAssertTrue(onIt.contains(localized("In progress", "进行中")), "the todo an Agent claimed: \(onIt)")
        XCTAssertTrue(onIt.contains("Claude Code"), "VoiceOver names the Agent behind the badge: \(onIt)")
        let mark = requireElement("todo-row-" + reminder).label
        XCTAssertTrue(mark.contains(localized("Reminder only", "仅提醒我")), "the reminder: \(mark)")
        shot("todo-rows")
    }

    // MARK: the thread

    /// The edit sheet leads to the page of the todo: who is on it, its thread, and a field for the next note.
    func testTheThreadOpensFromTheEditSheetAndTakesANote() {
        launch(tab: "todos")
        openProject()
        requireElement("todo-row-" + working).tap()
        requireElement("todo-edit-thread").tap()
        let list = requireElement("todo-detail")
        _ = requireElement("todo-detail-state-waiting")
        _ = requireElement("todo-thread-entry-entry-1")
        shot("todo-thread")
        // The question nobody answered yet is the thread's last entry, below the fold.
        var swipes = 0
        while !element("todo-thread-entry-entry-4").exists, swipes < 4 {
            list.swipeUp()
            swipes += 1
        }
        XCTAssertTrue(element("todo-thread-entry-entry-4").exists, "the last entry of the thread did not show")

        let field = requireElement("todo-note-field")
        field.tap()
        field.typeText("Keep the list plain")
        requireElement("todo-note-send").tap()
        // The Mac (the mock) took the note: the field is empty again and the thread ends with the note.
        let note = app.staticTexts.matching(NSPredicate(format: "label == %@", "Keep the list plain")).firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 20), "the note did not reach the thread")
        XCTAssertFalse((field.value as? String ?? "").contains("Keep the list"), "the field kept the note")
        shot("todo-thread-noted")
    }

    /// The person can take a todo back from the Agent that has it.
    func testTheClaimIsReleasedFromThePage() {
        launch(tab: "todos")
        openProject()
        requireElement("todo-row-" + working).tap()
        requireElement("todo-edit-thread").tap()
        requireElement("todo-detail-release").tap()
        XCTAssertTrue(gone("todo-detail-release"), "the claim stayed")
        // A question still waits on its thread, so the todo still waits for the person.
        _ = requireElement("todo-detail-state-waiting")
    }

    /// A finished todo opens its page from the history, and has no field for notes.
    func testAFinishedTodoOpensFromTheHistory() {
        launch(tab: "todos")
        openProject()
        reveal("todo-history-toggle").tap()
        reveal("todo-done-" + doneByAgent).tap()
        _ = requireElement("todo-detail")
        _ = requireElement("todo-detail-state-done")
        XCTAssertFalse(element("todo-note-field").exists, "a finished todo takes no notes")
    }

    // MARK: links in a message

    /// A link to a todo in the message is a chip on the web page that draws the message; it opens the todo's page over
    /// the request, whatever the state of the todo.
    func testAChipOnThePageOpensTheTodoPage() {
        launch(tab: "inbox", extra: ["-AHOpen", "req-todo-refs", "-AHWebTimeout", "60"])
        // (The sample message is Chinese in every language.)
        let chip = app.links.matching(NSPredicate(format: "label CONTAINS %@", "给 iOS 客户端补上待办页")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 60), "the chip did not show on the page")
        shot("todo-chips")
        chip.tap()
        _ = requireElement("todo-detail")
        _ = requireElement("todo-detail-state-waiting")
        // The page opens over the request: closing it leaves the request where it was.
        requireElement("todo-detail-done").tap()
        XCTAssertTrue(gone("todo-detail"), "the page did not close")
        _ = requireElement("request-title")
    }

    /// At the largest text size the page still shows where the todo stands and still takes a note.
    func testThePageReadsAtTheLargestTextSize() {
        launch(
            tab: "inbox",
            extra: [
                "-AHOpen", "req-todo-refs", "-AHWebMarkdown", "NO",
                "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
            ]
        )
        // Native text exposes the paragraph as one element. The link fills its first line at this size.
        let paragraph = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "给 iOS 客户端补上待办页")).firstMatch
        XCTAssertTrue(paragraph.waitForExistence(timeout: 30), "the paragraph did not show")
        paragraph.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.06)).tap()
        _ = requireElement("todo-detail")
        let status = requireElement("todo-detail-state-waiting")
        XCTAssertTrue(status.label.contains("Cursor"), status.label)
        XCTAssertTrue(app.staticTexts["Home MacBook Pro"].exists)
        _ = requireElement("todo-note-field")
        shot("todo-page-xxxl")
    }

    /// The same link in a question, which the native renderer draws.
    func testALinkInAQuestionOpensTheTodoPage() {
        launch(tab: "inbox", extra: ["-AHOpen", "req-todo-refs", "-AHWebMarkdown", "NO"])
        // Native SwiftUI exposes this whole line as one static text. Tap the linked
        // words in the Chinese fixture, two thirds of the way across the question.
        let question = app.staticTexts["要我接着做 待办页 吗？"]
        XCTAssertTrue(question.waitForExistence(timeout: 30))
        question.coordinate(withNormalizedOffset: CGVector(dx: 0.65, dy: 0.5)).tap()
        _ = requireElement("todo-detail")
        _ = requireElement("todo-detail-state-waiting")
        shot("todo-link-page")
    }
}
