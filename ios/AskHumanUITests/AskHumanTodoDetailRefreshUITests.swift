#if targetEnvironment(simulator)
import XCTest
import notify

@MainActor
final class AskHumanTodoDetailRefreshUITests: XCTestCase {
    private let app = XCUIApplication()
    private let channel = "com.naituw.askhuman.todo." + UUID().uuidString
    private let row = "todo-row-todo-ah-2"
    private let first = "Draft revision 1 is ready for review."
    private let incoming = "The wiki now includes the sync delay."

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if testRun!.totalFailureCount > 0 {
            try shot("failed-" + name.filter { $0.isLetter })
            print(app.debugDescription)
        }
    }

    private func launch(inbox: Bool = false, longThread: Bool = false) {
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", "todoCollab", "-AHLatency", "0.05", "-AHAutoAdvance", "NO",
            "-AHDeveloperMode", "NO", "-AHTab", inbox ? "inbox" : "todos", "-AHTodoDetailTest", channel,
            "-AHLongThread", longThread ? "YES" : "NO", "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
        ]
        if inbox { app.launchArguments += ["-AHOpen", "req-todo-refs", "-AHWebTimeout", "60"] }
        app.launch()
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func require(_ id: String) -> XCUIElement {
        let item = element(id)
        XCTAssertTrue(item.waitForExistence(timeout: 12), id)
        return item
    }

    private func openFromTodos(longThread: Bool = false) {
        launch(longThread: longThread)
        require("todo-project-a1b2c3d4e5f60001").tap()
        require(row).tap()
        require("todo-edit-thread").tap()
        XCTAssertTrue(element("todo-detail-state-claimed").waitForExistence(timeout: 10))
    }

    private func shot(_ name: String) throws {
        let screen = XCUIScreen.main.screenshot()
        if let dir = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] {
            let folder = URL(fileURLWithPath: dir)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try screen.pngRepresentation.write(to: folder.appendingPathComponent(name + ".png"))
        } else {
            let attachment = XCTAttachment(screenshot: screen)
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    /// Observe the same backend read for open and dismissed pages. For a note the
    /// mock holds the reply until the test has inspected the previous content.
    private func changeOnMac(_ command: String, expectRead: Bool) {
        let read = expectation(description: "Detail read after \(command)")
        read.isInverted = !expectRead
        var token: Int32 = 0
        let status = notify_register_dispatch(channel + ".read", &token, .main) { _ in read.fulfill() }
        XCTAssertEqual(status, 0)
        defer { notify_cancel(token) }
        notify_post(channel + "." + command)
        wait(for: [read], timeout: 3)
    }

    private func checkRefresh(_ scenario: String) throws {
        let old = app.staticTexts[first]
        XCTAssertTrue(old.waitForExistence(timeout: 5) && old.isHittable)
        XCTAssertFalse(app.staticTexts[incoming].exists)
        try shot(scenario + "-before")
        let start = Date()
        changeOnMac("note", expectRead: true)
        XCTAssertTrue(old.isHittable)
        XCTAssertTrue(element("todo-detail-state-claimed").isHittable)
        XCTAssertFalse(app.staticTexts[incoming].exists)
        try shot(scenario + "-during")
        notify_post(channel + ".resume")
        let note = app.staticTexts[incoming]
        XCTAssertTrue(note.waitForExistence(timeout: 4) && note.isHittable)
        let elapsed = Date().timeIntervalSince(start)
        print("\(scenario) Agent note visible in \(elapsed)s including held read")
        XCTAssertLessThan(elapsed, 5)
        XCTAssertTrue(old.isHittable)
        try shot(scenario + "-after")
    }

    func testTodosTabRefresh() throws {
        openFromTodos()
        try checkRefresh("S1")
    }

    func testInboxChipRefresh() throws {
        launch(inbox: true)
        let chip = app.links.matching(NSPredicate(format: "label CONTAINS %@", "把 todo-sync 的延迟说明写进 wiki")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 60))
        try shot("S2-chip")
        chip.tap()
        XCTAssertTrue(element("todo-detail-done").waitForExistence(timeout: 10))
        try checkRefresh("S2")
    }

    func testClosedDetailDoesNotReload() throws {
        openFromTodos()
        app.navigationBars["Todo details"].buttons.firstMatch.tap()
        require("todo-edit-cancel").tap()
        XCTAssertTrue(element("todo-detail").waitForNonExistence(timeout: 5))
        let item = require(row)
        XCTAssertTrue(item.label.contains("In progress"))
        try shot("S3-before")
        changeOnMac("unclaim", expectRead: false)
        XCTAssertTrue(item.isHittable)
        XCTAssertFalse(item.label.contains("In progress"))
        print("S3 claim disappeared from list with no detail read for 3s")
        try shot("S3-after")
    }

    func testThreadScrolling() throws {
        openFromTodos(longThread: true)
        let list = require("todo-detail")
        let field = require("todo-note-field")
        let sent = "Add a timing example"
        field.tap()
        field.typeText(sent)
        try shot("S4a-before")
        require("todo-note-send").tap()
        let own = app.staticTexts[sent]
        XCTAssertTrue(own.waitForExistence(timeout: 5))
        try shot("S4a-after")
        XCTAssertTrue(own.isHittable)
        XCTAssertLessThan(own.frame.maxY, field.frame.minY)
        print("S4a sent note bottom \(own.frame.maxY), composer top \(field.frame.minY)")

        // Read older entries. Check a visible line's position before looking for the new tail.
        list.swipeDown(velocity: .slow)
        let drafts = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Draft revision '"))
        let visible = drafts.allElementsBoundByIndex.filter { $0.isHittable }
        XCTAssertFalse(visible.isEmpty)
        let anchor = app.staticTexts[visible[visible.count / 2].label]
        XCTAssertFalse(own.exists && own.isHittable)
        let y = anchor.frame.minY
        try shot("S4b-before")
        changeOnMac("note", expectRead: true)
        notify_post(channel + ".resume")
        let lost = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false OR isHittable == false"), object: anchor)
        lost.isInverted = true
        wait(for: [lost], timeout: 2)
        try shot("S4b-after")
        print("S4b \(anchor.label) y \(y) -> \(anchor.frame.minY)")
        XCTAssertEqual(anchor.frame.minY, y, accuracy: 1)
        let note = app.staticTexts[incoming]
        XCTAssertFalse(note.exists && note.isHittable)
        for _ in 0..<4 {
            list.swipeUp()
            if note.exists && note.isHittable { break }
        }
        XCTAssertTrue(note.isHittable)
        try shot("S4b-tail")
    }
}
#endif
