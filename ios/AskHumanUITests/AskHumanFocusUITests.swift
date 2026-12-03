import XCTest

/// Answer fields must remain responsive when UIKit focus and SwiftUI updates overlap.
@MainActor
final class AskHumanFocusUITests: XCTestCase {
    private var app: XCUIApplication!
    private var lastEditor = 0

    override func setUp() async throws { continueAfterFailure = false }

    override func tearDown() async throws {
        guard let app else { return }
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func launch(_ request: String, extra: [String] = []) {
        app = XCUIApplication()
        app.launchArguments = [
            "-AHMock", "YES", "-AHOpen", request, "-AHLatency", "0.05", "-AHAutoAdvance", "NO",
            "-AHWebMarkdown", "NO", "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
        ] + extra
        lastEditor = 0
        app.launch()
    }

    private func editor(_ index: Int) -> XCUIElement {
        let field = app.textViews["answer-text-\(index)"]
        let scroll = app.scrollViews.containing(.textView, identifier: "answer-text-\(index)").firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 15))
        for _ in 0..<8 {
            if app.isTappable(field) {
                lastEditor = index
                return field
            }
            // On the screen but under a bar (see `AnswerBarSupport.swift`): just a little further, up or down.
            if field.isHittable { app.lift(field); continue }
            let surface = scroll.exists ? scroll : app!
            if index < lastEditor { surface.swipeDown(velocity: .fast) } else { surface.swipeUp(velocity: .fast) }
        }
        XCTAssertTrue(app.isTappable(field))
        return field
    }

    private func focus(_ index: Int) -> XCUIElement {
        let field = editor(index)
        field.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        return field
    }

    func testTappingAnAnswerAfterSceneReactivationKeepsTypingResponsive() {
        launch("req-next")
        let first = focus(0)
        first.typeText("Before ")
        XCUIDevice.shared.press(.home)
        app.activate()
        let resumed = focus(0)
        resumed.typeText("After")
        XCTAssertTrue((resumed.value as? String)?.contains("Before") == true)
        XCTAssertTrue((resumed.value as? String)?.contains("After") == true)
    }

    func testSwitchingAnswerFieldsDoesNotTypeIntoAnEarlierQuestion() {
        launch("req-migration")
        focus(0).typeText("One ")
        focus(1).typeText("Two")
        let first = focus(0)
        first.typeText("Again")
        XCTAssertTrue((first.value as? String)?.contains("One") == true)
        XCTAssertTrue((first.value as? String)?.contains("Again") == true)
        XCTAssertFalse((first.value as? String)?.contains("Two") == true)
        XCTAssertEqual(editor(1).value as? String, "Two")
    }

    func testQuestionCardKeepsEditorSelectionThroughNext() {
        launch("req-migration", extra: [
            "-AHInputCaretDiagnostics", "YES", "-AHArrivalMarkedTextFixture", "YES",
            "-AHArrival", "While answering", "-AHArrivalMotionDiagnostics", "YES", "-AHArrivalMotionSlowdown", "30",
        ])
        let next = app.buttons["next-button"]
        XCTAssertTrue(next.waitForExistence(timeout: 10))
        // Approach the middle field with the page controls. A flick to the end can put the
        // entire last card on screen, where the footer correctly offers only Send.
        func focusSource() -> XCUIElement {
            let field = app.textViews["answer-text-1"]
            if !next.exists {
                app.scrollViews.containing(.textView, identifier: "answer-text-1").firstMatch.swipeDown(velocity: .fast)
            }
            for _ in 0..<3 where !app.isTappable(field) { next.tap() }
            XCTAssertTrue(app.isTappable(field))
            return focus(1)
        }
        let source = focusSource()
        let composition = app.descendants(matching: .any)["arrival-motion-state"]
        let marked = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS 'composition=preserved'"), object: composition)
        XCTAssertEqual(XCTWaiter.wait(for: [marked], timeout: 20), .completed)

        next.tap()
        let caret = app.descendants(matching: .any)["answer-text-2-caret-state"]
        XCTAssertTrue(caret.waitForExistence(timeout: 5))
        XCTAssertEqual(source.value as? String, "ceshi")

        let destination = editor(2)
        app.typeText("Keep original")
        app.typeKey(.leftArrow, modifierFlags: [.alternate, .shift])
        let selected = NSPredicate(format: "value CONTAINS ';location=5;'")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: selected, object: caret)], timeout: 5), .completed)
        _ = focusSource()
        next.tap()
        XCTAssertTrue(app.keyboards.firstMatch.exists)
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: selected, object: caret)], timeout: 5), .completed)
        // Typing through the app replaces exactly the selected word in the responder that took the keyboard.
        app.typeText("replacement")
        XCTAssertEqual(destination.value as? String, "Keep replacement")
        XCTAssertEqual(source.value as? String, "ceshi")
    }
}
