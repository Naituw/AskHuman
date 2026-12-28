import XCTest
import UIKit

/// End-to-end simulator verification for dragging attachments into inputs/cards and pasting images or text
/// across all four attachment-capable surfaces (Question reply, Note reply, Agent interject, New task).
@MainActor
final class AskHumanAttachmentDropPasteUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        UIPasteboard.general.items = []
        app?.terminate()
        app = nil
    }

    private func launch(
        scenario: String,
        tab: String? = nil,
        open: String? = nil,
        openAgent: String? = nil,
        newTask: Bool = false
    ) {
        app = XCUIApplication()
        var args = [
            "-AHMock", "YES",
            "-AHScenario", scenario,
            "-AHLatency", "0.05",
            "-AHWebMarkdown", "NO",
            "-AHAutoAdvance", "NO",
            "-AHDeveloperMode", "NO",
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
        ]
        if let tab { args += ["-AHTab", tab] }
        if let open { args += ["-AHOpen", open] }
        if let openAgent { args += ["-AHOpenAgent", openAgent] }
        if newTask { args += ["-AHNewTask", "YES"] }
        app.launchArguments = args
        app.launch()
    }

    private func makeTestImage(color: UIColor = .systemBlue) -> UIImage {
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 64, height: 64))
        return renderer.image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 64, height: 64))
        }
    }

    private func reveal(_ element: XCUIElement, swipes: Int = 10) {
        for _ in 0..<swipes where !(element.exists && element.isHittable) {
            app.swipeUp(velocity: .slow)
        }
        XCTAssertTrue(element.waitForExistence(timeout: 10), "Expected \(element) to appear")
    }

    private func tapPasteMenu(on field: XCUIElement) {
        field.tap()
        let paste = app.menuItems["Paste"]
        if !paste.waitForExistence(timeout: 1.5) {
            field.tap()
        }
        if !paste.waitForExistence(timeout: 2.0) {
            field.press(forDuration: 0.8)
        }
        XCTAssertTrue(paste.waitForExistence(timeout: 5), "Expected Paste menu item to appear")
        paste.tap()
        // Dismiss iOS simulator's cross-process "Allow Paste" permission alert if it appears.
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let allow = springboard.buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 1.5) {
            allow.tap()
        }
    }

    private func waitForRemoveButtons(_ expected: Int, timeout: TimeInterval = 12, file: StaticString = #filePath, line: UInt = #line) {
        let predicate = NSPredicate(format: "count == %d", expected)
        let query = app.buttons.matching(NSPredicate(format: "label == 'Remove attachment'"))
        let expectation = XCTNSPredicateExpectation(predicate: predicate, object: query)
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: timeout), .completed,
                       "Expected \(expected) attachment(s), got \(query.count)", file: file, line: line)
    }

    func testSourceRejectsItsPictureAndFileOnEditorAndCard() {
        launch(scenario: "demo", open: "req-migration")
        let picture = app.buttons["asset-picture-asset-chart"]
        let file = app.buttons["asset-file-asset-plan"]
        let field = app.textViews["answer-text-0"]
        let attach = app.buttons["add-attachment-0"]
        XCTAssertTrue(picture.waitForExistence(timeout: 15))

        // Keep the drop away from the native scrolling bands and its source on screen.
        func position(_ target: XCUIElement) {
            let page = app.scrollViews.firstMatch
            let start = page.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.72))
            let offset = target.frame.midY - (page.frame.maxY - 180)
            if abs(offset) > 10 {
                start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -offset)),
                            withVelocity: .slow, thenHoldForDuration: 0.25)
            }
        }
        position(field)
        XCTAssertTrue(picture.isHittable && field.isHittable)
        picture.press(forDuration: 1.1, thenDragTo: field, withVelocity: .fast, thenHoldForDuration: 0.3)
        position(attach)
        XCTAssertTrue(file.isHittable && attach.isHittable)
        file.press(forDuration: 1.1, thenDragTo: attach, withVelocity: .fast, thenHoldForDuration: 0.3)
        XCTAssertFalse(app.buttons["Remove attachment"].exists)
        XCTAssertEqual(field.value as? String ?? "", "")
    }

    func testPictureDragFromRequestReachesInbox() {
        launch(scenario: "longs", open: "req-migration")
        let picture = app.buttons["asset-picture-asset-chart"]
        XCTAssertTrue(picture.waitForExistence(timeout: 15))
        let window = app.windows.firstMatch
        let destination = app.buttons["inbox-row-req-migration-2"]
        if !picture.isHittable {
            let start = window.coordinate(withNormalizedOffset: CGVector(dx: 0.72, dy: 0.7))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -230)),
                        withVelocity: .slow, thenHoldForDuration: 0.25)
        }
        XCTAssertTrue(picture.isHittable)
        if destination.exists && destination.isHittable {
            // A sidebar row remains a drop target after it has opened the other request.
            picture.press(forDuration: 1.1, thenDragTo: destination, withVelocity: .fast, thenHoldForDuration: 0.7)
            waitForRemoveButtons(1)
            XCTAssertEqual(app.staticTexts["request-title"].label, "Plan the orders table migration")
        } else {
            let overlay = app.buttons["Show Sidebar"].exists
            let edge = window.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5)).withOffset(CGVector(dx: 12, dy: 0))
            picture.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                .press(forDuration: 1.1, thenDragTo: edge, withVelocity: .fast, thenHoldForDuration: 1)
            if overlay {
                // Cancelling a drag closes a temporary sidebar without changing the request.
                XCTAssertTrue(app.buttons["Show Sidebar"].waitForExistence(timeout: 5))
                XCTAssertTrue(picture.isHittable)
            } else {
                XCTAssertTrue(destination.waitForExistence(timeout: 5))
                XCTAssertFalse(picture.exists)
            }
        }
    }

    func testPasteImageAndTextInQuestionReply() {
        launch(scenario: "demo", open: "req-migration")

        let field = app.textViews["answer-text-0"]
        reveal(field)

        UIPasteboard.general.image = makeTestImage(color: .systemOrange)
        tapPasteMenu(on: field)
        waitForRemoveButtons(1)
        XCTAssertEqual(field.value as? String ?? "", "")

        // Plain text paste must still insert text normally.
        UIPasteboard.general.string = "Looks good"
        tapPasteMenu(on: field)
        XCTAssertTrue((field.value as? String)?.contains("Looks good") == true)
        waitForRemoveButtons(1)
    }

    func testPasteImageInNoteReply() {
        launch(scenario: "notes")
        let note = app.descendants(matching: .any)["inbox-row-req-note-interject"]
        XCTAssertTrue(note.waitForExistence(timeout: 15))
        note.tap()

        let field = app.textViews["answer-text-0"]
        reveal(field)

        UIPasteboard.general.image = makeTestImage(color: .systemGreen)
        tapPasteMenu(on: field)
        waitForRemoveButtons(1)
    }

    func testPasteImageAndTextInInterjectBar() {
        launch(scenario: "demo", tab: "agents", openAgent: "claude:cc-flaky")

        let field = app.textViews["interject-field"]
        XCTAssertTrue(field.waitForExistence(timeout: 15))

        UIPasteboard.general.image = makeTestImage(color: .systemPurple)
        tapPasteMenu(on: field)
        waitForRemoveButtons(1)
        XCTAssertEqual(field.value as? String ?? "", "")

        UIPasteboard.general.string = "Check this screenshot"
        tapPasteMenu(on: field)
        XCTAssertTrue((field.value as? String)?.contains("Check this screenshot") == true)
        waitForRemoveButtons(1)
    }

    func testPasteImageInNewTaskSheet() {
        launch(scenario: "demo", tab: "agents", newTask: true)
        let field = app.textViews["task-text"]
        reveal(field)

        UIPasteboard.general.image = makeTestImage(color: .systemTeal)
        tapPasteMenu(on: field)

        let remove = app.buttons.matching(NSPredicate(format: "label == 'Remove attachment'")).firstMatch
        reveal(remove)
        XCTAssertTrue(remove.exists)
    }

    func testShareSheetOffersSaveImageInGalleryAndReplyViewer() {
        launch(scenario: "demo", open: "req-migration")

        // 1. Received image attachment in `ImageGalleryViewer`.
        let picture = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'asset-picture-'"))
            .firstMatch
        XCTAssertTrue(picture.waitForExistence(timeout: 15))
        picture.tap()

        let share = app.buttons["gallery-share"].firstMatch
        XCTAssertTrue(share.waitForExistence(timeout: 15))
        share.tap()

        let saveImage = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label == 'Save Image'"))
            .firstMatch
        if !saveImage.waitForExistence(timeout: 10) {
            // Scroll the activity sheet up in case "Save Image" sits below the fold.
            app.otherElements["ActivityListView"].firstMatch.swipeUp()
        }
        XCTAssertTrue(saveImage.waitForExistence(timeout: 10), "Expected 'Save Image' in gallery share sheet")
        saveImage.tap()

        // Allow Photos add-only permission if prompted on a fresh simulator.
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let allow = springboard.buttons["Allow"]
        if allow.waitForExistence(timeout: 2) { allow.tap() }

        let closeGallery = app.buttons["gallery-close"].firstMatch
        XCTAssertTrue(closeGallery.waitForExistence(timeout: 10))
        closeGallery.tap()

        // 2. Reply image attachment in `ReplyImageViewer`.
        let field = app.textViews["answer-text-0"]
        reveal(field)
        UIPasteboard.general.image = makeTestImage(color: .systemIndigo)
        tapPasteMenu(on: field)
        waitForRemoveButtons(1)

        let replyRow = app.staticTexts
            .matching(NSPredicate(format: "label ENDSWITH '.jpg'"))
            .firstMatch
        reveal(replyRow)
        replyRow.tap()

        let replyShare = app.buttons["reply-image-share"].firstMatch
        XCTAssertTrue(replyShare.waitForExistence(timeout: 10))
        replyShare.tap()

        if !saveImage.waitForExistence(timeout: 10) {
            app.otherElements["ActivityListView"].firstMatch.swipeUp()
        }
        XCTAssertTrue(saveImage.waitForExistence(timeout: 10), "Expected 'Save Image' in reply image share sheet")
        saveImage.tap()
        if allow.waitForExistence(timeout: 2) { allow.tap() }
        XCTAssertTrue(app.state == .runningForeground)
    }
}
