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

    func testDragPictureAndFileIntoQuestionReply() {
        launch(scenario: "demo", open: "req-migration")

        let picture = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'asset-picture-'"))
            .firstMatch
        let file = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'asset-file-'"))
            .firstMatch
        let field = app.textViews["answer-text-0"]

        // Bring both the message's attachments and question 0's reply field into the same viewport.
        XCTAssertTrue(picture.waitForExistence(timeout: 15))
        for _ in 0..<6 where !(picture.isHittable && field.isHittable) {
            app.swipeUp(velocity: .slow)
        }
        XCTAssertTrue(picture.isHittable, "Expected message picture to be visible for drag")
        XCTAssertTrue(field.isHittable, "Expected reply text field to be visible for drop")

        // Drag the message's picture straight onto the reply text input (`UIDropInteraction`).
        picture.press(forDuration: 1.5, thenDragTo: field, withVelocity: .slow, thenHoldForDuration: 0.3)
        waitForRemoveButtons(1)
        XCTAssertEqual(field.value as? String ?? "", "", "Dropping a picture must not insert text into the editor")

        // Drag the message's markdown file onto the reply area (`AttachmentSurfaceDropDelegate`).
        XCTAssertTrue(file.exists && file.isHittable)
        let attachButton = app.buttons["add-attachment-0"]
        XCTAssertTrue(attachButton.waitForExistence(timeout: 10))
        file.press(forDuration: 1.5, thenDragTo: attachButton, withVelocity: .slow, thenHoldForDuration: 0.3)
        waitForRemoveButtons(2)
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
